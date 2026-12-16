//! A Child reads the Hub as one target. Only the Hub expands a request to Pen members.
use super::*;
use crate::service::fleet_member::{FleetRole, MemberReader, MemberReport};
use goat2_contracts::fleet_update::FleetHostErrorReason;

pub(super) fn child_targets(
    mut found: Vec<FleetTarget>,
    device: Option<&str>,
    node: &str,
    filter: Option<&[String]>,
) -> Vec<FleetTarget> {
    let hub = found
        .iter()
        .find(|t| !t.is_local && Some(t.id.as_str()) == device)
        .cloned()
        .unwrap_or_else(|| FleetTarget {
            id: node.into(),
            host: node.into(),
            machine_label: node.into(),
            is_local: false,
            platform: "unknown".into(),
            aliases: vec![node.into()],
        });
    found.retain(|t| t.is_local);
    let local_keys: BTreeSet<_> = found.iter().flat_map(target_alias_keys).collect();
    let remote = filter.is_none_or(|names| {
        names.iter().any(|name| {
            !named_host_keys(std::slice::from_ref(name))
                .iter()
                .any(|k| local_keys.contains(k))
        })
    });
    let mut targets = filter_targets(found, filter);
    if remote {
        targets.push(hub);
    }
    targets
}

fn key_hub_view(hub: &FleetTarget, mut result: FleetUpdateCheckResult) -> TargetProbeOutcome {
    for row in &mut result.app_and_servers {
        if row.is_local || row.host == "local" {
            row.id = server_entry_id(hub, row.kind);
            row.host.clone_from(&hub.host);
            row.machine_label.clone_from(&hub.machine_label);
            row.is_local = false;
            row.is_home = true;
        }
    }
    for row in &mut result.runtimes {
        if row.host == "local" {
            row.id = format!("{}:{}", hub.id, row.runtime);
            row.host.clone_from(&hub.host);
            row.machine_label.clone_from(&hub.machine_label);
        }
    }
    for error in &mut result.errors {
        if error.host == "local" {
            error.host.clone_from(&hub.host);
        }
    }
    TargetProbeOutcome::Completed {
        target: hub.clone(),
        servers: result.app_and_servers,
        runtimes: result.runtimes,
        errors: result.errors,
        partial: result.checking_more,
        applies_itself: true,
    }
}

pub(super) async fn probe_hub(
    reader: &dyn MemberReader,
    target: &FleetTarget,
    linked: bool,
    runtimes: bool,
    force: bool,
    wait: Duration,
) -> TargetProbeOutcome {
    use FleetHostErrorReasonKnown::{HubTooOld, HubUnreachable};
    let name = &target.machine_label;
    let error = |reason: FleetHostErrorReasonKnown, error| FleetHostError {
        host: target.host.clone(),
        error,
        reason: Some(reason.into()),
    };
    let error = if !linked {
        error(
            HubUnreachable,
            format!(
                "{name} is this fleet's Hub and is not linked to this machine yet; check again once it is linked."
            ),
        )
    } else {
        match reader.hub_report(target, runtimes, force, wait).await {
            MemberReport::Answered(view) | MemberReport::AppliesItself(view) => {
                return key_hub_view(target, view);
            }
            MemberReport::TooOld => error(
                HubTooOld,
                format!("Update GOAT 2 on the Hub {name} to see this fleet."),
            ),
            MemberReport::NoAnswer { .. } => {
                return TargetProbeOutcome::Slow {
                    target: target.clone(),
                    error: error(
                        HubUnreachable,
                        format!("The Hub {name} did not answer. Check again."),
                    ),
                };
            }
            MemberReport::Unreachable(why) => error(
                HubUnreachable,
                format!("The Hub {name} cannot be reached: {why}"),
            ),
            MemberReport::NotMember => error(
                HubUnreachable,
                format!("The Hub {name} is no longer linked."),
            ),
        }
    };
    TargetProbeOutcome::Error { error }
}

/// Filter the response only. A retry replaces the Hub's entire cached view.
pub(super) fn project_hosts(
    mut result: FleetUpdateCheckResult,
    filter: &[String],
) -> FleetUpdateCheckResult {
    let keys = named_host_keys(filter);
    let named = |host: &str| {
        normalize_alias(host).is_some_and(|k| {
            keys.contains(&k) || k.strip_prefix("pen-").is_some_and(|k| keys.contains(k))
        })
    };
    let keep =
        |host: &str, id: &str| named(host) || id.split_once(':').is_some_and(|(id, _)| named(id));
    result.app_and_servers.retain(|r| keep(&r.host, &r.id));
    result.runtimes.retain(|r| keep(&r.host, &r.id));
    result.errors.retain(|e| {
        named(&e.host)
            || matches!(
                e.reason,
                Some(FleetHostErrorReason::HubUnreachable | FleetHostErrorReason::HubTooOld)
            )
    });
    result.timed_out_hosts.retain(|h| named(h));
    result
}

impl FleetUpdater {
    pub(super) fn fleet_role(&self) -> FleetRole {
        self.member_reader
            .get()
            .map_or(FleetRole::Standalone, |r| r.fleet_role())
    }

    /// On a Child: Pen members bound to this machine that the Hub's view in `check` does not cover (bound here but
    /// not yet on the Hub). An OpenCodex Home reads their activity directly instead of reading them as idle.
    pub async fn members_outside_hub_view(&self, check: &FleetUpdateCheckResult) -> Vec<String> {
        let FleetRole::Child { hub_device_id, .. } = self.fleet_role() else {
            return Vec::new();
        };
        let Ok(found) = self.discover_shared(None).await else {
            return Vec::new();
        };
        let covered = |t: &FleetTarget| {
            let prefix = format!("{}:", t.id);
            let row = |host: &str, id: &str| host == t.host || id.starts_with(&prefix);
            check.app_and_servers.iter().any(|r| row(&r.host, &r.id))
                || check.runtimes.iter().any(|r| row(&r.host, &r.id))
                || check.errors.iter().any(|e| e.host == t.host)
                || check.timed_out_hosts.iter().any(|h| h == &t.host)
        };
        found
            .into_iter()
            .filter(|t| !t.is_local && Some(t.id.as_str()) != hub_device_id.as_deref())
            .filter(|t| !covered(t))
            .map(|t| t.id)
            .collect()
    }
    fn require_hub(&self) -> Result<(), String> {
        if self.fleet_role() == FleetRole::Hub {
            Ok(())
        } else {
            Err("this machine is not the fleet's Pen Hub".into())
        }
    }
    pub async fn hub_report(
        &self,
        include_runtimes: bool,
        force: bool,
        asker: &str,
    ) -> Result<FleetUpdateCheckResult, String> {
        self.require_hub()?;
        let (members, mut view) = tokio::join!(
            self.discover_shared(None),
            self.check_as(include_runtimes, None, force, FleetRole::Hub)
        );
        if let Some(target) = members?
            .iter()
            .find(|t| !t.is_local && t.aliases.iter().any(|a| a == asker))
        {
            let prefix = format!("{}:", target.id);
            view.app_and_servers
                .retain(|r| r.host != target.host && !r.id.starts_with(&prefix));
            view.runtimes
                .retain(|r| r.host != target.host && !r.id.starts_with(&prefix));
            view.errors.retain(|e| e.host != target.host);
            view.timed_out_hosts.retain(|h| h != &target.host);
        }
        Ok(view)
    }

    pub async fn hub_apply(
        &self,
        servers: Vec<String>,
        runtimes: Vec<String>,
        force: bool,
        asker: &str,
    ) -> Result<FleetUpdateApplyResult, String> {
        self.require_hub()?;
        let _flight = self.apply_flight.lock().await;
        let servers = dedup_preserve_order(servers);
        let runtimes = dedup_preserve_order(runtimes);
        let mut snapshot = self
            .ensure_snapshot_for_ids(&servers, &runtimes, FleetRole::Hub)
            .await;
        self.require_hub()?;
        let members = self.discover_shared(None).await?;
        // Authorize and run against the same snapshot. No alias fallback or named SSH hosts.
        let allowed = |target: &FleetTarget| {
            target.is_local
                || members
                    .iter()
                    .any(|t| t.id == target.id && !t.aliases.iter().any(|a| a == asker))
        };
        let (servers, denied_servers): (Vec<_>, Vec<_>) = servers
            .into_iter()
            .partition(|id| snapshot.server_targets.get(id).is_some_and(allowed));
        let (runtimes, denied_runtimes): (Vec<_>, Vec<_>) = runtimes
            .into_iter()
            .partition(|id| snapshot.runtime_targets.get(id).is_some_and(allowed));
        let denied = refused_apply(
            &denied_servers,
            &denied_runtimes,
            "this Hub updates only itself and its Pen members for another machine",
        );
        // A Child that is also OpenCodex Home updates itself before sending this batch.
        // Confirm that change from its report. An absent or stale answer keeps the gate closed.
        if snapshot
            .check_result
            .runtimes
            .iter()
            .any(|r| r.open_codex_role == Some(OpenCodexRole::Child) && runtimes.contains(&r.id))
            && let Some(home) = snapshot.check_result.runtimes.iter_mut().find(|r| {
                r.open_codex_role == Some(OpenCodexRole::Home)
                    && r.update_available
                    && members
                        .iter()
                        .any(|t| t.host == r.host && t.aliases.iter().any(|a| a == asker))
            })
        {
            let fresh = self
                .check_within(
                    true,
                    Some(vec![home.host.clone()]),
                    true,
                    self.config.per_host_timeout,
                    false,
                    FleetRole::Hub,
                )
                .await;
            if let Some(row) = fresh
                .runtimes
                .into_iter()
                .find(|r| r.id == home.id && r.open_codex_role == Some(OpenCodexRole::Home))
            {
                *home = row;
            }
        }
        let mut applied = self
            .apply_on(
                snapshot,
                servers,
                runtimes,
                &HashMap::new(),
                ApplyMode::Fleet,
                Gate::from_force(force),
            )
            .await;
        applied.servers.extend(denied.servers);
        applied.runtimes.extend(denied.runtimes);
        Ok(tally(applied.servers, applied.runtimes))
    }
}

impl FleetUpdater {
    /// The caller holds apply_flight. The Hub owns the remote rollout. Only local ids enter apply_on here.
    pub(super) async fn apply_via_hub(
        &self,
        mut snapshot: CachedFleetSnapshot,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        force: bool,
        hub_id: Option<&str>,
    ) -> FleetUpdateApplyResult {
        let gate = Gate::from_force(force);
        let mut servers = vec![];
        let mut runtimes = vec![];
        let mut batches = MemberBatches::forced(force);
        let mut homes = vec![];
        let known = |t: &&FleetTarget| t.is_local || Some(t.id.as_str()) == hub_id;
        for (idx, id) in server_ids.iter().enumerate() {
            if let Some(t) = snapshot.server_targets.get(id).filter(known)
                && let Some(row) = snapshot
                    .check_result
                    .app_and_servers
                    .iter()
                    .find(|e| &e.id == id)
            {
                batches.add_server(t, idx, row.clone());
            } else {
                servers.push(unknown_target_result(id));
            }
        }
        for id in runtime_ids {
            if let Some(t) = snapshot.runtime_targets.get(&id).filter(known)
                && let Some(row) = snapshot.check_result.runtimes.iter().find(|e| e.id == id)
            {
                if t.is_local
                    && row.kind == FleetRuntimeKind::Opencodex
                    && row.open_codex_role == Some(OpenCodexRole::Home)
                {
                    homes.push(id);
                } else {
                    batches.add_runtime(t, row.clone());
                }
            } else {
                runtimes.push(unknown_target_result(&id));
            }
        }

        // A local Home must finish before any Child on the other side of the link.
        let mut failure = None;
        if !homes.is_empty() {
            let home = self
                .apply_on(
                    snapshot.clone(),
                    vec![],
                    homes,
                    &HashMap::new(),
                    ApplyMode::Fleet,
                    gate,
                )
                .await;
            failure = home.runtimes.iter().find_map(home_failure_of);
            runtimes.extend(home.runtimes);
        }
        let mut local = None;
        for mut batch in batches.into_batches() {
            if batch.target.is_local {
                local = Some(batch);
                continue;
            }
            batch.via_hub = true;
            if let Some(why) = &failure {
                batch.skip_children(why);
            }
            let remote = run_member_batch(
                self.member_reader.get().map(AsRef::as_ref),
                batch,
                self.config.member_apply_wait,
            )
            .await;
            servers.extend(remote.servers.into_iter().map(|(_, r)| r));
            for (role, item) in remote.runtimes {
                if role == Some(OpenCodexRole::Home) {
                    if let Some(why) = home_failure_of(&item) {
                        failure = Some(why);
                    } else if let Some(row) = snapshot
                        .check_result
                        .runtimes
                        .iter_mut()
                        .find(|r| r.id == item.id)
                    {
                        row.update_available = false;
                        row.current_version.clone_from(&item.to_version);
                    }
                }
                runtimes.push(item);
            }
        }
        if let Some(mut local) = local {
            if let Some(why) = failure {
                local.skip_children(&why);
            }
            let hub = snapshot
                .server_targets
                .values()
                .find(|t| Some(t.id.as_str()) == hub_id);
            local.gate_servers(|row| {
                local_server_block(row, hub, &servers, &snapshot.check_result.app_and_servers)
            });
            servers.extend(local.settled.servers.into_iter().map(|(_, s)| s));
            runtimes.extend(local.settled.runtimes.into_iter().map(|(_, r)| r));
            let result = self
                .apply_on(
                    snapshot,
                    local.servers.into_iter().map(|(_, e)| e.id).collect(),
                    local.runtimes.into_iter().map(|e| e.id).collect(),
                    &HashMap::new(),
                    ApplyMode::Fleet,
                    gate,
                )
                .await;
            servers.extend(result.servers);
            runtimes.extend(result.runtimes);
        } else {
            self.probes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|_, p| p.outcome.is_none());
        }
        servers.sort_by_key(|s| server_ids.iter().position(|id| *id == s.id));
        tally(servers, runtimes)
    }
}

/// A successful staged update does not make the running Hub ready for a Child.
fn local_server_block(
    row: &FleetServerUpdateEntry,
    hub: Option<&FleetTarget>,
    answers: &[FleetApplyItemResult],
    checked: &[FleetServerUpdateEntry],
) -> Option<String> {
    if !row.update_available {
        return None;
    }
    let Some(hub) = hub else {
        return Some("Hub server status is unavailable".into());
    };
    let id = server_entry_id(hub, FleetServerKind::HostServer);
    let answer = answers.iter().find(|s| s.id == id);
    match answer.map(|a| a.status) {
        // Not selected, or current on its own feed: the running Hub must still reach this row's version.
        None | Some(FleetApplyItemStatus::AlreadyCurrent) => {
            let ran = answer.map(|a| (a.id.clone(), a.to_version.clone()));
            child_server_hub_block_reason(
                row,
                &HashSet::from([hub.host.clone()]),
                None,
                checked,
                &ran.into_iter().collect(),
            )
        }
        Some(FleetApplyItemStatus::Updated) => Some(restarting_hub_reason(&hub.host, &row.host)),
        Some(_) => Some(format!(
            "Hub `{}` failed: {}",
            hub.host,
            answer
                .and_then(|a| a.error.as_deref())
                .unwrap_or("hub update did not complete")
        )),
    }
}
