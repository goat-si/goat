//! Run automatic fleet update rounds.

use super::*;

impl AutoUpdateRunner {
    /// `path` keeps the record across restarts (`<dataDir>/auto-update.json`); None keeps it in
    /// memory only.
    pub fn new(
        updater: Arc<FleetUpdater>,
        host: Arc<dyn AutoUpdateHost>,
        path: Option<PathBuf>,
    ) -> Self {
        let record = path
            .as_deref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<Record>(&bytes).ok())
            .unwrap_or_default();
        Self {
            updater,
            host,
            path,
            record: Mutex::new(record),
        }
    }

    /// Whether this Child's server stops waiting for its Home (#4768): the Home does not update its
    /// own server, or the wait for this release began [policy::MAX_HOME_SERVER_WAIT_MS] ago.
    fn home_server_wait_over(&self, local: &[Candidate], home: Option<Switches>, now: u64) -> bool {
        if home.is_some_and(|switches| !switches.servers) {
            return true;
        }
        let Some(to) = local
            .iter()
            .find(|c| c.kind == ItemKind::Server)
            .map(|c| c.to_version.clone())
        else {
            return false;
        };
        let mut record = self.lock();
        let since = match &record.home_server_wait {
            Some(wait) if wait.to == to => wait.since_ms,
            _ => {
                record.home_server_wait = Some(HomeServerWait { to, since_ms: now });
                now
            }
        };
        now.saturating_sub(since) >= policy::MAX_HOME_SERVER_WAIT_MS
    }

    /// The last round's state, as peers and the Update dialog show it. Reconciles any latched
    /// failure entries whose target version has already been reached by a manual or out-of-band
    /// update observed in the latest local check.
    pub fn state(&self) -> Option<FleetAutoUpdateState> {
        if let Some(check) = self.updater.latest_local_check() {
            self.clear_resolved_failures(&check);
        }
        self.lock().last.clone()
    }

    /// Prunes any latched failure entries (`failures`, `gave_up_reasons`, `last_failure`, and
    /// stale red `Failed` banner in `last`) whose probed local installed version is already `>=`
    /// the failed target version. Returns `true` when any stale entry was cleared.
    pub fn clear_resolved_failures(&self, check: &FleetUpdateCheckResult) -> bool {
        let mut probed: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
        for entry in &check.runtimes {
            if entry.host == "local"
                && let Some(cur) = entry.current_version.as_deref()
            {
                probed.insert(entry.id.as_str(), cur);
            }
        }
        for entry in &check.app_and_servers {
            if entry.host == "local"
                && entry.kind == FleetServerKind::HostServer
                && let Some(cur) = entry.current_version.as_deref()
            {
                probed.insert(entry.id.as_str(), cur);
            }
        }
        if probed.is_empty() {
            return false;
        }
        let caught_up = |current: &str, target: &str| {
            policy::version_at_least(current, target)
                || super::super::fleet_latest::compare_versions(current, target)
                    .is_some_and(|ord| ord != std::cmp::Ordering::Less)
        };
        let mut record = self.lock();
        let resolved_keys: Vec<String> = record
            .failures
            .keys()
            .filter(|key| {
                let Some((id, target_ver)) = key.rsplit_once('@') else {
                    return false;
                };
                probed.get(id).is_some_and(|cur| caught_up(cur, target_ver))
            })
            .cloned()
            .collect();
        if resolved_keys.is_empty() {
            return false;
        }
        for key in &resolved_keys {
            record.failures.remove(key);
            record.gave_up_reasons.remove(key);
        }
        if record.failures.is_empty() {
            record.not_before_ms = 0;
            record.last_failure = None;
            if let Some(last) = record.last.as_mut() {
                last.needs_person = None;
                let stale_failure_wait = last.outcome == FleetAutoUpdateOutcome::Waiting
                    && last
                        .detail
                        .as_deref()
                        .is_some_and(|d| d.starts_with("Retrying after a failure:"));
                if last.outcome == FleetAutoUpdateOutcome::Failed || stale_failure_wait {
                    last.outcome = FleetAutoUpdateOutcome::UpToDate;
                    last.detail = None;
                    last.next_attempt_at = None;
                    last.at = Some(goat2_host_kit::util::rfc3339_from_ms(self.host.now_ms()));
                }
            }
        }
        let snapshot = record.clone();
        drop(record);
        self.save(&snapshot);
        true
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, record: &Record) {
        let Some(path) = self.path.as_deref() else {
            return;
        };
        let Ok(bytes) = serde_json::to_vec_pretty(record) else {
            return;
        };
        // Flushed before it replaces the record: a crash leaves the old or the new one (#4768).
        if let Err(e) = crate::update::activation::write_atomic(path, &bytes) {
            tracing::warn!(error = %e, "auto-update: could not save the record");
        }
    }

    fn finish(&self, last: FleetAutoUpdateState) -> FleetAutoUpdateState {
        let mut record = self.lock();
        record.last = Some(last.clone());
        let snapshot = record.clone();
        drop(record);
        self.save(&snapshot);
        last
    }

    /// Wakes every [policy::ACTIVATION_INTERVAL_MS] until `stop` turns true. The first round runs
    /// one interval after start, as GOAT 1 waits before its first activation (autoUpdate.ts:120).
    pub async fn run(self: Arc<Self>, mut stop: tokio::sync::watch::Receiver<bool>) {
        // Child server updates a restart of this Hub deferred (#4768), resumed once Pen links are up;
        // it ends with this loop, also when the host aborts it.
        let _rollout = super::super::fleet_updater::AbortOnDrop(tokio::spawn(
            Arc::clone(&self.updater).run_rollout(Duration::from_secs(60)),
        ));
        loop {
            let wait = tokio::time::sleep(Duration::from_millis(policy::ACTIVATION_INTERVAL_MS));
            tokio::select! {
                () = wait => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return;
                    }
                    continue;
                }
            }
            if *stop.borrow() {
                return;
            }
            let state = self.run_round().await;
            tracing::info!(outcome = ?state.outcome, detail = ?state.detail, "auto-update round");
        }
    }

    /// One round: read this machine's rows (and its Home's when it is an OpenCodex Child), decide
    /// with [policy::plan_round], update what is due, record the outcome.
    pub async fn run_round(&self) -> FleetAutoUpdateState {
        let now = self.host.now_ms();
        let own = self.host.switches();
        if let Some(quiet) = self.quiet_until_next_check(own, now).await {
            return quiet;
        }
        let mut check = match self.local_check().await {
            Ok(check) => check,
            Err(why) => {
                let next = now + policy::ACTIVATION_INTERVAL_MS;
                return self.finish(state(
                    own,
                    None,
                    FleetAutoUpdateOutcome::Waiting,
                    Some(why),
                    now,
                    Some(next),
                ));
            }
        };
        self.clear_resolved_failures(&check);
        // A part of this machine's check that failed (the runtime probe on Windows) stays visible:
        // a round that has nothing else to do says so instead of "up to date".
        let partial_failure = check
            .errors
            .iter()
            .find(|e| e.host == "local")
            .map(|e| format!("Could not check part of this machine: {}", e.error));
        {
            let mut record = self.lock();
            record.last_check_ms = now;
            record.server_feed = local_server_feed(&check);
        }
        let role = local_role(&check);
        let mut follows_home = None;
        let mut home_view = None;
        let mut home_switches = None;
        let mut home_label = None;
        let mut children_busy: Option<u32> = Some(0);
        // Probing the whole fleet costs an SSH round trip per machine: a Child does it when an
        // OpenCodex update (the only one that follows its Home) is due, or hourly to find its Home
        // again; a Home does it before it restarts OpenCodex, to see that every Child is idle.
        let local = self.local_candidates(&check);
        if role == Some(Role::Child) {
            // OpenCodex and the server (#4768: it waits, bounded, for a Home that is behind) read
            // their Home's rows now.
            let gated = local
                .iter()
                .any(|c| matches!(c.kind, ItemKind::OpenCodex | ItemKind::Server));
            let cached = self
                .lock()
                .home
                .clone()
                .filter(|h| now.saturating_sub(h.found_ms) < policy::CHECK_INTERVAL_MS);
            let home = match cached {
                Some(home) if !gated => Some((home.target_id, home.label, None)),
                _ => {
                    check = self.updater.check_with_force(true, None, true).await;
                    let found = find_home(&check);
                    self.lock().home = found.as_ref().map(|(target_id, label, _)| HomeRef {
                        target_id: target_id.clone(),
                        label: label.clone(),
                        found_ms: now,
                    });
                    found.map(|(id, label, view)| (id, label, Some(view)))
                }
            };
            if let Some((target_id, label, view)) = home {
                home_switches = self.host.home_switches(&target_id).await;
                follows_home = home_switches.map(|_| label.clone());
                home_label = Some(label);
                home_view = view;
                if let Some(view) = home_view.as_mut() {
                    view.server_wait_over = self.home_server_wait_over(&local, home_switches, now);
                }
            }
        } else if role == Some(Role::Home) && local.iter().any(|c| c.kind == ItemKind::OpenCodex) {
            check = self.updater.check_with_force(true, None, true).await;
            let mut children: Vec<String> = check
                .runtimes
                .iter()
                .filter(|e| {
                    e.host != "local"
                        && e.kind == FleetRuntimeKind::Opencodex
                        && e.open_codex_role == Some(OpenCodexRole::Child)
                })
                .map(|e| target_id_of(&e.id, &e.runtime).to_owned())
                .collect();
            // A Child reads the fleet through its Hub: a machine linked to this Home but not yet to the Hub is not
            // in that view, and may be one of its Children at work.
            children.extend(self.updater.members_outside_hub_view(&check).await);
            children_busy = Some(0);
            for child in &children {
                children_busy = match (children_busy, self.host.machine_busy(child).await) {
                    (Some(sum), Some(n)) => Some(sum.saturating_add(n)),
                    _ => None,
                };
            }
            // A Child the check did not reach (timed out, still running, or failed) has no row
            // here and may be working: an incomplete fleet is never read as idle.
            if check.checking_more || !check.timed_out_hosts.is_empty() || !check.errors.is_empty()
            {
                children_busy = None;
            }
        }
        // The whole-fleet check re-probed this machine and replaced the rows apply reads: when it
        // reports another OpenCodex role, nothing is planned on the role read first (an OpenCodex
        // apply would run without the Home or Children checks that role required).
        if local_role(&check) != role {
            return self.finish(state(
                own,
                None,
                FleetAutoUpdateOutcome::Waiting,
                Some(
                    "This machine's OpenCodex role changed during the check; checking again soon"
                        .to_owned(),
                ),
                now,
                Some(now + policy::ACTIVATION_INTERVAL_MS),
            ));
        }
        let switches = policy::effective_switches(own, role, home_switches);
        // A Child that cannot read its Home's switches updates no runtime; its server still follows
        // this machine's own switch (GOAT 1 never ties the server to OpenCodex).
        let home_unread = (role == Some(Role::Child) && home_switches.is_none()).then(|| {
            let home = home_label.unwrap_or_else(|| "its OpenCodex Home".to_owned());
            format!("Waiting to read {home}'s automatic-update settings")
        });

        if let Some(done) = self.settle_pending_server(&check, switches, &follows_home, now) {
            return done;
        }

        let candidates = self.local_candidates(&check);
        let memory = {
            let record = self.lock();
            Memory {
                failures: record.failures.clone(),
                not_before_ms: record.not_before_ms,
                interrupted: record.interrupted.iter().cloned().collect(),
            }
        };
        let context = policy::Context {
            busy_threads: self.host.busy_threads(),
            role,
            home: home_view.as_ref(),
            children_busy,
            interrupt: self.host.update_window_end().is_some(),
        };
        let plan = policy::plan_round(switches, &context, &candidates, &memory, now);
        if let Some(wait) = plan.wait {
            let (outcome, detail, next) = match wait {
                Wait::Off => (FleetAutoUpdateOutcome::Off, None, None),
                Wait::Busy { threads } => (
                    FleetAutoUpdateOutcome::Waiting,
                    Some(format!(
                        "Waiting for {threads} running thread{} to finish",
                        if threads == 1 { "" } else { "s" }
                    )),
                    Some(now + policy::ACTIVATION_INTERVAL_MS),
                ),
                Wait::ActivityUnknown => (
                    FleetAutoUpdateOutcome::Waiting,
                    Some("Waiting: could not read this machine's activity".to_owned()),
                    Some(now + policy::ACTIVATION_INTERVAL_MS),
                ),
                Wait::BackingOff { until_ms } => (
                    FleetAutoUpdateOutcome::Waiting,
                    self.lock()
                        .last_failure
                        .clone()
                        .map(|d| format!("Retrying after a failure: {d}")),
                    Some(until_ms),
                ),
            };
            return self.finish(state(switches, follows_home, outcome, detail, now, next));
        }
        let reasons = self.lock().gave_up_reasons.clone();
        let mut needs = held_needs(&plan.held, &reasons);
        if plan.apply.is_empty() {
            // Say why runtimes wait only when one is held back for it: an unread Home turns this
            // Child's runtime switch off (effective_switches). Other reasons (gave up) show as such.
            let held_for_home = plan
                .held
                .iter()
                .any(|(c, h)| c.kind != ItemKind::Server && *h == Held::SwitchedOff);
            if let Some(detail) = home_unread.filter(|_| held_for_home) {
                return self.finish(with_needs(
                    state(
                        switches,
                        None,
                        FleetAutoUpdateOutcome::Waiting,
                        Some(detail),
                        now,
                        Some(now + policy::ACTIVATION_INTERVAL_MS),
                    ),
                    &needs,
                ));
            }

            let held = held_state(switches, follows_home.clone(), &plan.held, &reasons, now);
            if let Some(detail) =
                partial_failure.filter(|_| held.outcome == FleetAutoUpdateOutcome::UpToDate)
            {
                return self.finish(with_needs(
                    state(
                        switches,
                        follows_home,
                        FleetAutoUpdateOutcome::Waiting,
                        Some(detail),
                        now,
                        Some(now + policy::ACTIVATION_INTERVAL_MS),
                    ),
                    &needs,
                ));
            }
            return self.finish(with_needs(held, &needs));
        }

        let (servers, mut runtimes): (Vec<Candidate>, Vec<Candidate>) = plan
            .apply
            .into_iter()
            .partition(|c| c.kind == ItemKind::Server);
        let mut outcomes: Vec<(Candidate, bool)> = Vec::new();
        // Failures no retry can fix, with what the person must do: left to them at once.
        let mut gave_up: Vec<(Candidate, String)> = Vec::new();
        let mut done: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();

        // Close admission, then look again: a run that started after the plan keeps everything
        // for the next round. The hold lasts through every replacement of this round.
        let idle = self.host.hold_new_work();
        let stops_work = idle.is_none() && self.host.update_window_end().is_some();
        let hold = match idle {
            None if stops_work => self.host.hold_new_work_now(),
            hold => hold,
        };
        let Some(hold) = hold else {
            let threads = self.host.busy_threads().unwrap_or(1);
            return self.finish(state(
                switches,
                follows_home,
                FleetAutoUpdateOutcome::Waiting,
                Some(format!(
                    "Waiting for {threads} running thread{} to finish",
                    if threads == 1 { "" } else { "s" }
                )),
                now,
                Some(now + policy::ACTIVATION_INTERVAL_MS),
            ));
        };
        // Released only once this machine's own updates have ended, also when an installer outlives its wait
        // or this round is cancelled (fleet_updater::SettlingHolds).
        let hold = self.updater.settling_hold(hold);
        // Planned for an idle machine, and a run began since: these wait for it (#7237).
        let mut waits = false;
        if stops_work {
            let planned = runtimes.len();
            runtimes.retain(|c| c.kind != ItemKind::OpenCodex);
            waits = runtimes.len() < planned;
        }

        if !runtimes.is_empty() {
            let ids: Vec<String> = runtimes.iter().map(|c| c.id.clone()).collect();
            // Exactly the versions this round validated (a Child's against its Home).
            let expected: std::collections::HashMap<String, String> = runtimes
                .iter()
                .map(|c| (c.id.clone(), c.to_version.clone()))
                .collect();
            let apply = self.updater.apply_expecting(Vec::new(), ids, &expected);
            match tokio::time::timeout(ROUND_APPLY_DEADLINE, apply).await {
                Ok(result) => {
                    for candidate in runtimes {
                        let item = result.runtimes.iter().find(|r| r.id == candidate.id);
                        match item.map(|r| (r.status, r.error.clone(), r.to_version.clone())) {
                            Some((FleetApplyItemStatus::Updated, _, Some(now_on)))
                                if candidate.from_version.as_deref() == Some(now_on.as_str()) =>
                            {
                                // The updater ran but the runtime still reports its old version.
                                failed.push(format!("{}: still on {now_on}", candidate.label));
                                outcomes.push((candidate, false));
                            }
                            Some((
                                FleetApplyItemStatus::Updated
                                | FleetApplyItemStatus::AlreadyCurrent,
                                _,
                                _,
                            )) => {
                                done.push(delta(&candidate));
                                outcomes.push((candidate, true));
                            }
                            Some((FleetApplyItemStatus::Skipped, error, _)) => {
                                failed.push(format!(
                                    "{}: {}",
                                    candidate.label,
                                    error.unwrap_or_else(|| "skipped".to_owned())
                                ))
                            }
                            Some((FleetApplyItemStatus::Failed, error, _)) => {
                                let error = error.unwrap_or_else(|| "failed".to_owned());
                                if let Some(action) =
                                    super::super::runtime_update_failure::needs_person(&error)
                                {
                                    tracing::warn!(%error, "auto-update: {} needs a person", candidate.label);
                                    needs.push(format!("{}: {action}", candidate.label));
                                    gave_up.push((candidate, action));
                                    continue;
                                }
                                failed.push(format!("{}: {error}", candidate.label));
                                outcomes.push((candidate, false));
                            }
                            None => {
                                failed.push(format!("{}: no result", candidate.label));
                                outcomes.push((candidate, false));
                            }
                        }
                    }
                }
                Err(_) => {
                    for candidate in runtimes {
                        failed.push(format!(
                            "{}: did not finish in {} min",
                            candidate.label,
                            ROUND_APPLY_DEADLINE.as_secs() / 60
                        ));
                        outcomes.push((candidate, false));
                    }
                }
            }
        }

        // The server goes last: its replacement restarts this host. Admission stays closed until
        // the restart, or until the updater has ended ([hold_until_updater_ends]). A runtime
        // that failed this round never holds it back (GOAT 1 updates its server on its own loop,
        // autoUpdate.ts:104-216); that failure stays in the record and the state's detail.
        let mut server = servers.into_iter().next();
        let mut stop_work_until = None;
        if stops_work && let Some(candidate) = &server {
            // Read again: the installs above may have outlasted the window, and a run may have
            // begun after a plan that allowed a second try only on an idle machine.
            let key = policy::target_key(candidate);
            stop_work_until = self
                .host
                .update_window_end()
                .filter(|_| self.lock().interrupted.as_ref() != Some(&key));
            if stop_work_until.is_some() {
                self.lock().interrupted = Some(key);
            } else {
                server = None;
                waits = true;
            }
        }
        if let Some(server) = server {
            let pending = PendingServer {
                id: server.id.clone(),
                from: server.from_version.clone(),
                to: server.to_version.clone(),
                started_ms: now,
                until_ms: stop_work_until,
            };
            self.record(&outcomes, &gave_up, now);
            {
                let mut record = self.lock();
                record.pending_server = Some(pending);
                record.started_here = true;
                let mut summary = done.clone();
                summary.push(delta(&server));
                let mut summary = summary.join(", ");
                if !failed.is_empty() {
                    let failure = failed.join("; ");
                    record.last_failure = Some(failure.clone());
                    summary = format!("{summary}; {failure}");
                }
                record.last = Some(with_needs(
                    state(
                        switches,
                        follows_home.clone(),
                        FleetAutoUpdateOutcome::Updating,
                        Some(summary),
                        now,
                        None,
                    ),
                    &needs,
                ));
                let snapshot = record.clone();
                drop(record);
                self.save(&snapshot);
            }
            outcomes.clear();
            // The start blocks (systemd-run's confirmation; on Windows schtasks and PowerShell
            // through task::ProcessRunner, which drives a runtime of its own and panics on an async
            // worker): it runs on the blocking pool.
            let started = {
                let host = Arc::clone(&self.host);
                let version = server.to_version.clone();
                tokio::task::spawn_blocking(move || {
                    host.start_server_replacement(&version, stop_work_until)
                })
                .await
                .unwrap_or_else(|e| Err(format!("could not start the server update: {e}")))
            };
            match started {
                Err(error) => {
                    let mut record = self.lock();
                    record.pending_server = None;
                    if stop_work_until.is_some() {
                        record.interrupted = None;
                    }
                    drop(record);
                    failed.push(format!("{SERVER_LABEL}: {error}"));
                    outcomes.push((server, false));
                }
                Ok(watch) => {
                    tokio::spawn(hold_until_updater_ends(watch, Arc::clone(&self.host), hold));
                    return self.state().unwrap_or_else(|| {
                        state(
                            switches,
                            follows_home,
                            FleetAutoUpdateOutcome::Updating,
                            None,
                            now,
                            None,
                        )
                    });
                }
            }
        }

        drop(hold);
        let next = self.record(&outcomes, &gave_up, now);
        let next = next.or_else(|| waits.then_some(now + policy::ACTIVATION_INTERVAL_MS));
        let (outcome, detail) = if waits && failed.is_empty() && done.is_empty() {
            (
                FleetAutoUpdateOutcome::Waiting,
                "Waiting for running threads to finish".to_owned(),
            )
        } else if failed.is_empty() && done.is_empty() {
            (FleetAutoUpdateOutcome::UpToDate, String::new())
        } else if failed.is_empty() {
            (FleetAutoUpdateOutcome::Updated, done.join(", "))
        } else if done.is_empty() {
            (FleetAutoUpdateOutcome::Failed, failed.join("; "))
        } else {
            (
                FleetAutoUpdateOutcome::Failed,
                format!("{}; {}", done.join(", "), failed.join("; ")),
            )
        };
        if outcome == FleetAutoUpdateOutcome::Failed {
            self.lock().last_failure = Some(failed.join("; "));
        }
        self.finish(with_needs(
            state(
                switches,
                follows_home,
                outcome,
                (!detail.is_empty()).then_some(detail),
                now,
                next,
            ),
            &needs,
        ))
    }

    /// GOAT 1 reads the release feed every 6 h (autoUpdate.ts:29): when the last round found
    /// nothing to do (or its switches were off) and they have not changed, the next runtime probe
    /// waits for [policy::CHECK_INTERVAL_MS]. Busy, failed and updating rounds keep the 10 min pace.
    /// A host that replaces its own server still reads the server feed alone every round (one small
    /// cached HTTP read): a new release ends the quiet at once, so an idle machine takes it within
    /// [policy::ACTIVATION_INTERVAL_MS] (owner 2026-12-05: idle machines update first).
    async fn quiet_until_next_check(
        &self,
        own: Switches,
        now: u64,
    ) -> Option<FleetAutoUpdateState> {
        let (last, seen) = {
            let record = self.lock();
            let last = record.last.clone()?;
            let quiet = matches!(
                last.outcome,
                FleetAutoUpdateOutcome::UpToDate | FleetAutoUpdateOutcome::Off
            ) && record.pending_server.is_none()
                && last.follows_home.is_none()
                && last.runtimes == own.runtimes
                && last.servers == own.servers
                && now.saturating_sub(record.last_check_ms) < policy::CHECK_INTERVAL_MS;
            if !quiet {
                return None;
            }
            (last, record.server_feed.clone())
        };
        if own.servers && self.host.replaces_own_server() {
            let feed = self.updater.latest_server_release().await;
            if feed.is_some_and(|feed| seen.as_deref().map(str::trim) != Some(feed.trim())) {
                return None;
            }
        }
        Some(last)
    }

    /// This machine's rows, fresh (forced past the 60 s probe cache) and complete: a check that is
    /// still running after the 15 s soft budget is joined until [LOCAL_CHECK_PATIENCE]; a check
    /// that cannot finish, or that read nothing for this machine, is never read as "up to date".
    /// When only part of it failed (the runtime probe on Windows, or a server probe), the rows it
    /// did read still update on their own: a missing row is never a candidate, so nothing moves
    /// on a guess (a missing OpenCodex row leaves the role unknown).
    async fn local_check(&self) -> Result<FleetUpdateCheckResult, String> {
        let hosts = Some(vec!["local".to_owned()]);
        let mut check = self
            .updater
            .check_with_force(true, hosts.clone(), true)
            .await;
        let deadline = tokio::time::Instant::now() + LOCAL_CHECK_PATIENCE;
        while check.checking_more && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(5)).await;
            check = self
                .updater
                .check_with_force(true, hosts.clone(), false)
                .await;
        }
        if check.checking_more || check.timed_out_hosts.iter().any(|h| h == "local") {
            return Err("Could not finish checking this machine; trying again soon".to_owned());
        }
        let read_local_rows = check.app_and_servers.iter().any(|e| e.host == "local")
            || check.runtimes.iter().any(|e| e.host == "local");
        if let Some(error) = check
            .errors
            .iter()
            .find(|e| e.host == "fleet" || (e.host == "local" && !read_local_rows))
        {
            return Err(format!("Could not check this machine: {}", error.error));
        }
        for error in check.errors.iter().filter(|e| e.host == "local") {
            tracing::warn!(error = %error.error, "auto-update: part of this machine's check failed");
        }
        Ok(check)
    }

    /// Applies [policy::record_round] to the stored record, then leaves each `gave_up` target to a
    /// person with its reason ([policy::give_up]; it sets no backoff); returns when the next attempt
    /// may run.
    fn record(
        &self,
        outcomes: &[(Candidate, bool)],
        gave_up: &[(Candidate, String)],
        now: u64,
    ) -> Option<u64> {
        let mut record = self.lock();
        let mut memory = Memory {
            failures: std::mem::take(&mut record.failures),
            not_before_ms: record.not_before_ms,
            ..Memory::default()
        };
        policy::record_round(&mut memory, outcomes, now);
        for (candidate, reason) in gave_up {
            policy::give_up(&mut memory, candidate);
            record
                .gave_up_reasons
                .insert(policy::target_key(candidate), reason.clone());
        }
        record
            .gave_up_reasons
            .retain(|key, _| memory.failures.contains_key(key));
        record.failures = memory.failures;
        record.not_before_ms = memory.not_before_ms;
        (record.not_before_ms > now).then_some(record.not_before_ms)
    }

    /// Confirms or fails a server replacement started in an earlier round; while it is still
    /// within [SERVER_CONFIRM_MS] nothing else starts.
    fn settle_pending_server(
        &self,
        check: &FleetUpdateCheckResult,
        switches: Switches,
        follows_home: &Option<String>,
        now: u64,
    ) -> Option<FleetAutoUpdateState> {
        let pending = self.lock().pending_server.clone()?;
        let current = check
            .app_and_servers
            .iter()
            .find(|e| e.host == "local" && e.kind == FleetServerKind::HostServer)
            .and_then(|e| e.current_version.clone());
        let candidate = Candidate {
            id: pending.id.clone(),
            kind: ItemKind::Server,
            label: SERVER_LABEL.to_owned(),
            from_version: pending.from.clone(),
            to_version: pending.to.clone(),
        };
        // This round could not read the server's version (its probe failed): neither confirmed
        // nor failed. The replacement stays pending and is judged on a round that reads it.
        let Some(current) = current else {
            return Some(self.finish(state(
                switches,
                follows_home.clone(),
                FleetAutoUpdateOutcome::Waiting,
                Some(format!(
                    "{}: could not read this machine's server version to confirm it; checking again soon",
                    delta(&candidate)
                )),
                now,
                Some(now + policy::ACTIVATION_INTERVAL_MS),
            )));
        };
        // On the target or past it (a later release, or the same one spelled `v0.5.0`): confirmed
        // (#4768: an exact string never confirmed a server that came back newer).
        let came_back =
            current.trim() == pending.to.trim() || policy::version_at_least(&current, &pending.to);
        if !came_back && now.saturating_sub(pending.started_ms) < SERVER_CONFIRM_MS {
            return Some(state(
                switches,
                follows_home.clone(),
                FleetAutoUpdateOutcome::Updating,
                Some(delta(&candidate)),
                now,
                Some(pending.started_ms + SERVER_CONFIRM_MS),
            ));
        }
        // Still this process on its old version after the window: nothing was stopped, and running out of
        // time says nothing about the version. The next window tries it again.
        let out_of_time = !came_back
            && self.lock().started_here
            && pending.until_ms.is_some_and(|end| now >= end);
        {
            let mut record = self.lock();
            record.pending_server = None;
            // Confirmed, or the updater ended without stopping this process: no thread was stopped
            // for nothing, so a later window may try again.
            if came_back || record.started_here {
                record.interrupted = None;
            }
        }
        if out_of_time {
            return Some(self.finish(state(
                switches,
                follows_home.clone(),
                FleetAutoUpdateOutcome::Waiting,
                Some(format!(
                    "{}: not installed before the update window ended",
                    delta(&candidate)
                )),
                now,
                Some(now + policy::ACTIVATION_INTERVAL_MS),
            )));
        }
        let next = self.record(&[(candidate.clone(), came_back)], &[], now);
        let last = if came_back {
            state(
                switches,
                follows_home.clone(),
                FleetAutoUpdateOutcome::Updated,
                Some(delta(&candidate)),
                now,
                None,
            )
        } else {
            let detail = format!(
                "{}: did not come back on {} (still {})",
                SERVER_LABEL, pending.to, current
            );
            self.lock().last_failure = Some(detail.clone());
            state(
                switches,
                follows_home.clone(),
                FleetAutoUpdateOutcome::Failed,
                Some(detail),
                now,
                next,
            )
        };
        Some(self.finish(last))
    }

    fn local_candidates(&self, check: &FleetUpdateCheckResult) -> Vec<Candidate> {
        // Runtimes no turned-on, signed-in provider runs are left to the Update dialog.
        let holds = self
            .host
            .providers()
            .map(|list| super::super::runtime_providers::automatic_update_holds(&list))
            .unwrap_or_default();
        // A machine with a silent OpenCodex may be a Child, whose Home decides about these updates.
        let silent =
            (check.errors.iter()).any(|e| e.host == "local" && e.error == SILENT_OPENCODEX);
        let mut out: Vec<Candidate> = check
            .runtimes
            .iter()
            .filter(|e| !silent && e.host == "local" && e.selectable && e.update_available)
            .filter(|e| !holds.contains_key(e.runtime.as_str()))
            .filter_map(|e| {
                Some(Candidate {
                    id: e.id.clone(),
                    kind: if e.kind == FleetRuntimeKind::Opencodex {
                        ItemKind::OpenCodex
                    } else {
                        ItemKind::ProviderCli
                    },
                    label: runtime_label(&e.runtime),
                    from_version: e.current_version.clone(),
                    to_version: e.available_version.clone()?,
                })
            })
            .collect();
        if self.host.replaces_own_server() {
            out.extend(
                check
                    .app_and_servers
                    .iter()
                    .filter(|e| {
                        e.host == "local"
                            && e.kind == FleetServerKind::HostServer
                            && e.selectable
                            && e.update_available
                    })
                    .filter_map(|e| {
                        Some(Candidate {
                            id: e.id.clone(),
                            kind: ItemKind::Server,
                            label: SERVER_LABEL.to_owned(),
                            from_version: e.current_version.clone(),
                            to_version: e.available_version.clone()?,
                        })
                    }),
            );
        }
        out
    }
}
