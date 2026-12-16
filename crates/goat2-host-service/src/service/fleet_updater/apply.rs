//! Fleet updater apply operations.

use super::*;

impl FleetUpdater {
    /// Applies selected server and runtime updates across the fleet.
    ///
    /// Always enforces the OpenCodex Home-before-Children invariant (`open_codex_order_enforced =
    /// true`): all selected OpenCodex Home instances update and finish strictly before any
    /// OpenCodex Child starts. If any Home fails, all selected Children are skipped fail-closed
    /// without invoking the backend.
    pub async fn apply(
        &self,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
    ) -> FleetUpdateApplyResult {
        self.apply_with(server_ids, runtime_ids, false).await
    }

    /// The Update dialog's apply (#4750): each selected row waits (skipped, with
    /// [goat2_contracts::FleetApplyWaiting]) while threads work on its machine or that cannot be
    /// read, unless `force`, a person's "Force update now", runs it anyway. This machine closes
    /// admission of new runs while its own rows update (the hold automatic updates take).
    pub async fn apply_with(
        &self,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        force: bool,
    ) -> FleetUpdateApplyResult {
        let _flight = self.apply_flight.lock().await;
        let server_ids = dedup_preserve_order(server_ids);
        let runtime_ids = dedup_preserve_order(runtime_ids);
        let role = self.fleet_role();
        let snapshot = self
            .ensure_snapshot_for_ids(&server_ids, &runtime_ids, role.clone())
            .await;
        if let FleetRole::Child { hub_device_id, .. } = role {
            return self
                .apply_via_hub(
                    snapshot,
                    server_ids,
                    runtime_ids,
                    force,
                    hub_device_id.as_deref(),
                )
                .await;
        }
        self.apply_on(
            snapshot,
            server_ids,
            runtime_ids,
            &HashMap::new(),
            ApplyMode::Fleet,
            Gate::from_force(force),
        )
        .await
    }

    /// [FleetUpdater::apply], refusing a runtime whose offered version is no longer the one in
    /// `expected` (id -> version): automatic updates validate a version (a Child against its
    /// Home) and must not apply a newer offer a concurrent check put in the shared snapshot.
    pub async fn apply_expecting(
        &self,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        expected: &HashMap<String, String>,
    ) -> FleetUpdateApplyResult {
        let _flight = self.apply_flight.lock().await;
        let server_ids = dedup_preserve_order(server_ids);
        let runtime_ids = dedup_preserve_order(runtime_ids);

        let snapshot = self
            .ensure_snapshot_for_ids(&server_ids, &runtime_ids, self.fleet_role())
            .await;
        self.apply_on(
            snapshot,
            server_ids,
            runtime_ids,
            expected,
            ApplyMode::Fleet,
            // Automatic updates hold this machine idle and check Children themselves.
            Gate::Automatic,
        )
        .await
    }

    /// Another machine's Update dialog asks this machine, a Pen member, to apply some of its own rows
    /// (`fleet_update_apply` over Pen): ids as this machine reports them (`local:server`,
    /// `local:<runtime>`); any other id is refused, so an asker never reaches a third machine through
    /// this one. The rows are read from a fresh check of this machine. The asker already ordered the
    /// fleet (Hub and OpenCodex Home first), so this machine's own view of the fleet does not order
    /// them again. A server update here restarts this host only after this answer is returned
    /// ([FleetBackend::start_staged_server_update]). Refused while another apply runs here.
    pub async fn member_apply(
        &self,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        force: bool,
    ) -> FleetUpdateApplyResult {
        let server_ids = dedup_preserve_order(server_ids);
        let runtime_ids = dedup_preserve_order(runtime_ids);
        let Ok(_flight) = self.apply_flight.try_lock() else {
            return refused_apply(
                &server_ids,
                &runtime_ids,
                "another update is running on that machine; check again when it ends",
            );
        };
        let _ = self
            .check_within(
                true,
                Some(vec!["local".to_owned()]),
                false,
                self.config.per_host_timeout,
                true,
                self.fleet_role(),
            )
            .await;
        let snapshot = self.read_cache().unwrap_or_else(empty_snapshot);
        self.apply_on(
            snapshot,
            server_ids,
            runtime_ids,
            &HashMap::new(),
            ApplyMode::Member,
            Gate::from_force(force),
        )
        .await
    }

    pub(super) async fn apply_on(
        &self,
        snapshot: CachedFleetSnapshot,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        expected: &HashMap<String, String>,
        mode: ApplyMode,
        gate: Gate,
    ) -> FleetUpdateApplyResult {
        // Pen members that apply their own updates get their rows in one request each (members.rs).
        let reader = match mode {
            ApplyMode::Fleet => self.member_reader.get().cloned(),
            ApplyMode::Member => None,
        };
        let self_applying =
            |target: &FleetTarget| reader.is_some() && snapshot.self_applying.contains(&target.id);
        // A member asked by an automatic round or a forced apply runs its rows; asked by the dialog,
        // it lets them wait for its own threads too.
        let mut batches = MemberBatches::forced(gate != Gate::Idle);
        // #4750: which machines' rows wait, and this machine's admission hold while its rows run.
        let (waiting, holds) = self
            .activity_gate(
                &snapshot,
                &server_ids,
                &runtime_ids,
                mode,
                gate,
                &self_applying,
            )
            .await;
        // This machine's admission stays closed until what this apply started here has ended (an installer
        // GOAT stopped waiting for, this machine's own server updater), also when this apply is cancelled.
        let _settling = self.settling(holds);
        let waiting_on = |target: &FleetTarget| waiting.get(&target.id).cloned();

        let mut resolved_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> = Vec::new();
        let mut server_results: Vec<(usize, FleetApplyItemResult)> = Vec::new();
        for (idx, req_id) in server_ids.iter().enumerate() {
            if let Some((entry, target)) =
                resolve_server_entry(&snapshot, req_id).filter(|(_, t)| mode.reaches(t))
            {
                if let Some(short_circuit) = check_server_entry_actionable(entry) {
                    server_results.push((idx, short_circuit));
                } else if let Some(wait) = waiting_on(target) {
                    server_results.push((idx, waiting_server_result(entry, target, wait)));
                } else if self_applying(target) {
                    batches.add_server(target, idx, entry.clone());
                } else {
                    resolved_servers.push((idx, entry.clone(), target.clone()));
                }
            } else {
                server_results.push((idx, unknown_target_result(req_id)));
            }
        }

        let mut provider_clis: Vec<(usize, FleetRuntimeUpdateEntry, FleetTarget)> = Vec::new();
        let mut pre_failed_runtimes: Vec<FleetApplyItemResult> = Vec::new();
        let mut opencodex_homes: Vec<(FleetRuntimeUpdateEntry, FleetTarget)> = Vec::new();
        let mut opencodex_children: Vec<(FleetRuntimeUpdateEntry, FleetTarget)> = Vec::new();
        let mut opencodex_standalone: Vec<(FleetRuntimeUpdateEntry, FleetTarget)> = Vec::new();
        let mut unknown_runtime_results: Vec<FleetApplyItemResult> = Vec::new();

        for (idx, req_id) in runtime_ids.iter().enumerate() {
            if let Some((entry, target)) =
                resolve_runtime_entry(&snapshot, req_id).filter(|(_, t)| mode.reaches(t))
            {
                if let Some(want) = expected.get(req_id)
                    && entry.available_version.as_deref() != Some(want.as_str())
                {
                    pre_failed_runtimes.push(FleetApplyItemResult {
                        id: entry.id.clone(),
                        host: entry.host.clone(),
                        target: entry.runtime.clone(),
                        status: FleetApplyItemStatus::Skipped,
                        from_version: entry.current_version.clone(),
                        to_version: None,
                        open_codex_role: entry.open_codex_role,
                        error: Some(format!(
                            "the offered version changed from {want} to {}; it is checked again",
                            entry.available_version.as_deref().unwrap_or("unknown")
                        )),
                        waiting: None,
                    });
                    continue;
                }
                if let Some(wait) = waiting_on(target) {
                    pre_failed_runtimes.push(waiting_runtime_result(entry, target, wait));
                    continue;
                }
                if self_applying(target) {
                    batches.add_runtime(target, entry.clone());
                    continue;
                }
                match entry.kind {
                    FleetRuntimeKind::ProviderCli => {
                        if let Some(short_circuit) = check_runtime_entry_actionable(entry) {
                            pre_failed_runtimes.push(short_circuit);
                        } else {
                            provider_clis.push((idx, entry.clone(), target.clone()));
                        }
                    }
                    FleetRuntimeKind::Opencodex => match entry.open_codex_role {
                        Some(OpenCodexRole::Home) => {
                            opencodex_homes.push((entry.clone(), target.clone()));
                        }
                        Some(OpenCodexRole::Child) => {
                            opencodex_children.push((entry.clone(), target.clone()));
                        }
                        None => {
                            if let Some(short_circuit) = check_runtime_entry_actionable(entry) {
                                pre_failed_runtimes.push(short_circuit);
                            } else {
                                opencodex_standalone.push((entry.clone(), target.clone()));
                            }
                        }
                    },
                }
            } else {
                unknown_runtime_results.push(unknown_target_result(req_id));
            }
        }

        // 1. Apply selected servers with strict Hub-before-Children ordering.
        // Only the local host (`is_local`) is the GOAT server Hub for this fleet apply.
        // Remote peers are never server Hubs just because they run OpenCodex Home (ordered
        // independently in step 3/4) or report a DesktopApp row.
        let hub_hosts: HashSet<String> = snapshot
            .check_result
            .app_and_servers
            .iter()
            .filter(|s| s.is_local)
            .map(|s| s.host.clone())
            .collect();

        let mut hub_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> = Vec::new();
        let mut child_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> = Vec::new();
        for item in resolved_servers {
            // A member's own apply: its asker already put Hubs first.
            if mode == ApplyMode::Member
                || hub_hosts.contains(&item.1.host)
                || (hub_hosts.is_empty() && item.1.is_local)
            {
                hub_servers.push(item);
            } else {
                child_servers.push(item);
            }
        }
        let mut phased = batches.phase(&hub_hosts);
        let member_wait = self.config.member_apply_wait;

        let (mut executed_hub_servers, hub_members) = tokio::join!(
            self.run_server_applies(hub_servers),
            run_member_batches(
                reader.clone(),
                std::mem::take(&mut phased.hubs),
                member_wait
            )
        );
        // A Hub updated here (this machine's own server) or by a member itself is staged, and runs its
        // new version only after the restart that follows this apply: it does not count as on that
        // version for its children yet. A Hub updated over SSH was restarted and checked healthy.
        let restarts_later: HashSet<String> = hub_members
            .servers
            .iter()
            .map(|(_, res)| res.id.clone())
            .chain(std::iter::once("local:server".to_owned()))
            .collect();
        executed_hub_servers.extend(hub_members.servers);
        let mut member_runtimes = hub_members.runtimes;
        let mut hub_server_failure: Option<String> = None;
        let mut updated_hub_versions: HashMap<String, Option<String>> = HashMap::new();
        let mut restarting_hub: Option<String> = None;
        for (_, res) in &executed_hub_servers {
            match res.status {
                FleetApplyItemStatus::Updated if restarts_later.contains(&res.id) => {
                    restarting_hub.get_or_insert_with(|| res.host.clone());
                }
                FleetApplyItemStatus::Updated | FleetApplyItemStatus::AlreadyCurrent => {
                    updated_hub_versions.insert(res.id.clone(), res.to_version.clone());
                }
                FleetApplyItemStatus::Failed | FleetApplyItemStatus::Skipped => {
                    if hub_server_failure.is_none() {
                        let why = res
                            .error
                            .clone()
                            .filter(|e| !e.trim().is_empty())
                            .unwrap_or_else(|| "hub update did not complete".to_owned());
                        hub_server_failure = Some(format!("Hub `{}` failed: {why}", res.host));
                    }
                }
            }
        }
        let local_restart_version = executed_hub_servers
            .iter()
            .find(|(_, res)| {
                res.id == "local:server" && res.status == FleetApplyItemStatus::Updated
            })
            .and_then(|(_, res)| res.to_version.clone());
        server_results.extend(executed_hub_servers);

        let hub_block = |entry: &FleetServerUpdateEntry| {
            // A child with nothing to change waits for no Hub (its apply changes nothing there).
            if !entry.update_available {
                return None;
            }
            if let Some(hub) = &restarting_hub {
                return Some(restarting_hub_reason(hub, &entry.host));
            }
            child_server_hub_block_reason(
                entry,
                &hub_hosts,
                hub_server_failure.as_deref(),
                &snapshot.check_result.app_and_servers,
                &updated_hub_versions,
            )
        };
        let mut allowed_child_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> =
            Vec::new();
        // Children skipped only because this Hub restarts onto its new server: recorded before that
        // restart, then applied once it is back (#4768, fleet_updater/rollout.rs).
        let mut after_restart: Vec<String> = Vec::new();
        for (idx, entry, target) in child_servers {
            if let Some(reason) = hub_block(&entry) {
                if local_restart_version.is_some() {
                    after_restart.push(entry.id.clone());
                }
                server_results.push((
                    idx,
                    FleetApplyItemResult {
                        id: entry.id,
                        host: entry.host,
                        target: server_kind_target_name(entry.kind).to_string(),
                        status: FleetApplyItemStatus::Skipped,
                        from_version: entry.current_version,
                        to_version: None,
                        open_codex_role: None,
                        error: Some(format!("skipped child server update: {reason}")),
                        waiting: None,
                    },
                ));
            } else {
                allowed_child_servers.push((idx, entry, target));
            }
        }

        for batch in &mut phased.child_servers {
            if local_restart_version.is_some() {
                after_restart.extend(batch.server_ids_blocked_by(hub_block));
            }
            batch.gate_servers(hub_block);
        }
        let (executed_child_servers, child_server_members) = tokio::join!(
            self.run_server_applies(allowed_child_servers),
            run_member_batches(
                reader.clone(),
                std::mem::take(&mut phased.child_servers),
                member_wait
            )
        );
        server_results.extend(executed_child_servers);
        server_results.extend(child_server_members.servers);
        member_runtimes.extend(child_server_members.runtimes);

        // 2. Apply selected provider CLIs in place with bounded concurrency.
        let mut provider_results = self.run_runtime_applies_indexed(provider_clis).await;
        provider_results.sort_by_key(|(idx, _)| *idx);
        let mut runtimes: Vec<FleetApplyItemResult> =
            provider_results.into_iter().map(|(_, item)| item).collect();
        runtimes.extend(pre_failed_runtimes);

        // 3. Apply selected OpenCodex runtimes with strict Home-before-Children ordering.
        opencodex_homes.sort_by(|a, b| a.0.id.cmp(&b.0.id));
        opencodex_children.sort_by(|a, b| a.0.id.cmp(&b.0.id));
        opencodex_standalone.sort_by(|a, b| a.0.id.cmp(&b.0.id));

        let mut home_failure: Option<String> = None;
        let mut had_selected_home = !opencodex_homes.is_empty();
        // Homes on members that apply their own updates went out with the Hub or child servers.
        for (role, outcome) in &member_runtimes {
            if *role != Some(OpenCodexRole::Home) {
                continue;
            }
            had_selected_home = true;
            if home_failure.is_none() {
                home_failure = home_failure_of(outcome);
            }
        }
        runtimes.extend(member_runtimes.into_iter().map(|(_, item)| item));
        for (entry, target) in opencodex_homes {
            let outcome = if let Some(short_circuit) = check_runtime_entry_actionable(&entry) {
                short_circuit
            } else {
                self.execute_single_runtime_apply(&target, &entry).await
            };
            if home_failure.is_none() {
                home_failure = home_failure_of(&outcome);
            }
            runtimes.push(outcome);
        }

        // Fail-closed: if Children are selected without a selected Home, verify a Home is
        // confirmed present and already up to date in the fleet snapshot before updating Children
        // (a member's own apply: its asker did).
        let selected_children =
            !opencodex_children.is_empty() || phased.children.iter().any(|b| b.has_child());
        if mode == ApplyMode::Fleet && !had_selected_home && selected_children {
            let known_homes: Vec<&FleetRuntimeUpdateEntry> = snapshot
                .check_result
                .runtimes
                .iter()
                .filter(|r| {
                    r.kind == FleetRuntimeKind::Opencodex
                        && r.open_codex_role == Some(OpenCodexRole::Home)
                })
                .collect();
            if known_homes.is_empty() {
                home_failure = Some(
                    "Home failed: OpenCodex Home is not a Pen-connected machine or did not answer; connect it with Pen (or name its SSH host) before updating Children"
                        .to_string(),
                );
            } else if let Some(outdated_home) = known_homes
                .iter()
                .find(|h| h.update_available || h.available_version.is_none())
            {
                home_failure = Some(format!(
                    "Home failed: OpenCodex Home '{}' is not confirmed up to date and must update before Children",
                    outdated_home.host
                ));
            }
        }

        if let Some(ref err) = home_failure {
            // Fail-closed: never update any OpenCodex Child when Home failed, is missing, or is outdated.
            for (entry, _target) in opencodex_children {
                runtimes.push(FleetApplyItemResult {
                    id: entry.id,
                    host: entry.host,
                    target: entry.runtime,
                    status: FleetApplyItemStatus::Skipped,
                    from_version: entry.current_version,
                    to_version: None,
                    open_codex_role: Some(OpenCodexRole::Child),
                    error: Some(format!("skipped OpenCodex Child update because {err}")),
                    waiting: None,
                });
            }
        } else if !opencodex_children.is_empty() {
            let mut actionable_children = Vec::new();
            for (idx, (entry, target)) in opencodex_children.into_iter().enumerate() {
                if let Some(short_circuit) = check_runtime_entry_actionable(&entry) {
                    runtimes.push(short_circuit);
                } else {
                    actionable_children.push((idx, entry, target));
                }
            }
            let mut child_results = self.run_runtime_applies_indexed(actionable_children).await;
            child_results.sort_by_key(|(idx, _)| *idx);
            runtimes.extend(child_results.into_iter().map(|(_, item)| item));
        }

        if !opencodex_standalone.is_empty() {
            let indexed_standalone: Vec<(usize, FleetRuntimeUpdateEntry, FleetTarget)> =
                opencodex_standalone
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (entry, target))| (idx, entry, target))
                    .collect();
            let mut standalone_results = self.run_runtime_applies_indexed(indexed_standalone).await;
            standalone_results.sort_by_key(|(idx, _)| *idx);
            runtimes.extend(standalone_results.into_iter().map(|(_, item)| item));
        }

        runtimes.extend(unknown_runtime_results);

        // 4. Members with an OpenCodex Child row go after every Home (that row skipped when a Home
        // failed); their server row is checked against the Hubs unless it is one.
        if !phased.children.is_empty() {
            let child_block = |entry: &FleetServerUpdateEntry| {
                if hub_hosts.contains(&entry.host) {
                    None
                } else {
                    hub_block(entry)
                }
            };
            for batch in &mut phased.children {
                // Skipped only because this Hub restarts: resumed after the restart like the plain
                // child servers above (#4768).
                if local_restart_version.is_some() {
                    after_restart.extend(batch.server_ids_blocked_by(child_block));
                }
                batch.gate_servers(child_block);
                if let Some(err) = &home_failure {
                    batch.skip_children(err);
                }
            }
            let late = run_member_batches(reader.clone(), phased.children, member_wait).await;
            server_results.extend(late.servers);
            runtimes.extend(late.runtimes.into_iter().map(|(_, item)| item));
        }

        server_results.sort_by_key(|(idx, _)| *idx);
        let mut servers: Vec<FleetApplyItemResult> =
            server_results.into_iter().map(|(_, item)| item).collect();

        if mode == ApplyMode::Fleet
            && let Some(version) = &local_restart_version
        {
            self.record_rollout(version, gate == Gate::Forced, &after_restart);
        }

        // This machine's own server restarts last, once everything else is done and right before
        // this answer goes out (to this machine's client, or to the machine that asked over Pen).
        if let Some(own) = servers
            .iter_mut()
            .find(|item| item.id == "local:server" && item.status == FleetApplyItemStatus::Updated)
            && let Err(err) = self
                .backend
                .start_staged_server_update(gate == Gate::Forced)
                .await
        {
            own.status = FleetApplyItemStatus::Failed;
            own.to_version = None;
            own.error = Some(format!(
                "the new server release was installed, but its restart did not start: {err}"
            ));
        }

        // Finished probes describe the fleet before this apply: drop them so the next check (the dialog,
        // the badge) probes again instead of showing an update that was just installed. Running probes stay.
        self.probes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|_, probe| probe.outcome.is_none());

        tally(servers, runtimes)
    }
}
pub(super) fn tally(
    servers: Vec<FleetApplyItemResult>,
    runtimes: Vec<FleetApplyItemResult>,
) -> FleetUpdateApplyResult {
    let mut succeeded: u32 = 0;
    let mut failed: u32 = 0;
    let mut skipped: u32 = 0;
    for item in servers.iter().chain(runtimes.iter()) {
        match item.status {
            FleetApplyItemStatus::Updated | FleetApplyItemStatus::AlreadyCurrent => {
                succeeded = succeeded.saturating_add(1);
            }
            FleetApplyItemStatus::Failed => {
                failed = failed.saturating_add(1);
            }
            FleetApplyItemStatus::Skipped => {
                skipped = skipped.saturating_add(1);
            }
        }
    }

    FleetUpdateApplyResult {
        // Policy invariant: the coordinator always enforces Home-before-Children ordering.
        open_codex_order_enforced: true,
        servers,
        runtimes,
        succeeded,
        failed,
        skipped,
    }
}
