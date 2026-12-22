//! The longer [WsHost] reads and writes, as `Host` methods the trait implementation calls:
//! fleet snapshots, usage rows and observers, read reservations and client preference checks.

use super::*;

impl Host {
    #[allow(clippy::result_large_err)] // reason: large error type kept as is
    pub(super) async fn reserve_read_now(
        &self,
        client_request_id: &str,
        args: Value,
    ) -> Result<(), crate::api::CommandError> {
        if client_request_id.is_empty() {
            return Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is empty",
            ));
        }
        let args = digest_of(&args);
        let _admission = self.inner.command_lock.lock("reserve_read").await;
        let _refresh = REFRESH_ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
        let conflict = || {
            Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            ))
        };
        if self
            .inner
            .in_flight
            .lock()
            .expect("in flight")
            .get(client_request_id)
            .is_some_and(|running| running.args != args)
        {
            return conflict();
        }
        let mut dedupe = self.inner.dedupe.lock().expect("dedupe");
        match dedupe.get(client_request_id) {
            Some(entry) if entry.rerun && entry.args.as_ref() == Some(&args) => Ok(()),
            Some(_) => conflict(),
            None => {
                dedupe.insert_read(
                    client_request_id.to_owned(),
                    DedupeEntry {
                        args: Some(args),
                        rebuilt: None,
                        reply: Ok(CommandValue::default()),
                        rerun: true,
                    },
                );
                Ok(())
            }
        }
    }

    pub(super) fn checked_client_preferences_update(
        &self,
        patch: goat2_contracts::ClientPreferencesPatch,
    ) -> Result<goat2_contracts::ClientPreferences, Box<crate::api::CommandError>> {
        if patch
            .onboarding_started_at
            .as_deref()
            .is_some_and(|value| chrono::DateTime::parse_from_rfc3339(value).is_err())
            || patch
                .onboarding_completed_at
                .as_deref()
                .is_some_and(|value| chrono::DateTime::parse_from_rfc3339(value).is_err())
            || patch
                .default_model_selection
                .as_ref()
                .and_then(|value| value.as_ref())
                .is_some_and(|value| {
                    !goat2_contracts::project_ops::valid_client_model_selection(value)
                })
        {
            return Err(Box::new(crate::api::command_error(
                crate::api::Reason::InvalidParams,
                "invalid client preferences",
            )));
        }
        self.inner
            .appearance
            .update_preferences(patch)
            .map_err(|e| {
                Box::new(crate::api::command_error(
                    crate::api::Reason::NotAvailable,
                    e,
                ))
            })
    }

    pub(super) fn fleet_observer_guard(&self) -> Option<Box<dyn std::any::Any + Send + Sync>> {
        struct FleetObserverGuard {
            count: Arc<std::sync::atomic::AtomicUsize>,
            pen_links: Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
            _pen_guard: Option<crate::pen_links::PenObserverGuard>,
        }
        impl Drop for FleetObserverGuard {
            fn drop(&mut self) {
                self.count
                    .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                self._pen_guard.take();
                if let Some(links) = self
                    .pen_links
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone()
                {
                    links.notify_observer_change();
                }
            }
        }
        self.inner
            .mesh
            .fleet_observers()
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let pen_guard = self
            .inner
            .mesh
            .with_pen_links(|links| links.map(|links| links.acquire_observer()));
        Some(Box::new(FleetObserverGuard {
            count: Arc::clone(self.inner.mesh.fleet_observers()),
            pen_links: Arc::clone(self.inner.mesh.pen_links_slot()),
            _pen_guard: pen_guard,
        }))
    }

    pub(super) fn fleet_snapshot(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
        let machine = match self.fleet_machine()? {
            Ok(machine) => machine,
            Err(reason) => return Some(Err(reason)),
        };
        let status = crate::api::WsHost::host_status(self)?;
        let folders_not_responding = status.folders_not_responding;
        let reading = self.latest_fleet_reading();
        let active_work = *self.watch_active_runs().borrow();
        let sample = reading
            .and_then(|reading| {
                goat2_fleet::host_sample(
                    &reading,
                    status.pressure,
                    status.disk,
                    status.admission,
                    active_work,
                )
            })
            .map(|mut sample| {
                sample.folders_not_responding = folders_not_responding;
                sample.availability = goat2_fleet::availability::class(&self.inner.opts.data_dir);
                sample
            });
        let mut snapshot = goat2_fleet::this_device(
            machine.clone(),
            &goat2_host_kit::build_info::version(),
            sample,
            self.fleet_work(),
        );
        // Remote mesh machines bound and tracked over Pen 2 (Bridge #1).
        if let Some(links) = self.inner.mesh.pen_links_expect() {
            snapshot.relay = links.fleet_relay_usage();
            for remote in links.fleet_machines() {
                if remote.status.machine.node_id != machine.node_id {
                    snapshot.machines.push(remote);
                }
            }
        }
        // alerts only the host knows: refused mesh hellos (R-D S16), sorted by key
        snapshot.alerts = self.inner.mesh.identity_alerts().list();
        // the control record's leader, Home, voters and quorum (P4-15), while it runs
        if let Some(cp) = self.inner.mesh.control_plane().get() {
            (snapshot.control_plane, snapshot.home) = cp.fleet_metadata();
            if cp.is_auto() && snapshot.control_plane.is_some() {
                // An empty list means this host coordinates moves but has no safe target.
                let mut ready = Vec::new();
                if self.fleet_hub_enabled()
                    && let Some(node) = cp.node()
                {
                    let metrics = node.metrics_view();
                    let targets = node.try_read(|state| {
                        let owner = state.hub.as_ref()?;
                        if !owner.ready()
                            || owner.grant.is_some()
                            || metrics.leader.is_none()
                            || (metrics.leading && !metrics.quorum_fresh)
                        {
                            return None;
                        }
                        let online = crate::control_plane::hub_ops::is_machine_online(
                            &snapshot,
                            &owner.owner,
                        );
                        let mut ids = Vec::new();
                        if online {
                            // The owner copies its bots to the target as part of the move, so an
                            // online move needs no earlier copy.
                            for id in metrics.voters.iter().chain(&metrics.learners) {
                                if id != &owner.owner
                                    && !state.pool_is_worker(id)
                                    && owner.reservations.get(id).is_some_and(|node| {
                                        state.entry_format_of(*node)
                                            >= goat2_control::state::HUB_ENTRY_VERSION
                                    })
                                    && crate::control_plane::hub_ops::is_machine_online(
                                        &snapshot, id,
                                    )
                                    && crate::control_plane::hub_ops::check_machine_eligibility(
                                        &snapshot, id,
                                    )
                                    .is_ok()
                                {
                                    ids.push(id.clone());
                                }
                            }
                            return Some(ids);
                        }
                        if owner.dirty.is_some() {
                            return None;
                        }
                        for receipt in &owner.clean.as_ref()?.receipts {
                            let id = &receipt.replica;
                            let eligible = metrics.voters.contains(id) && metrics.voters.len() >= 3;
                            if receipt.generation == owner.generation
                                && receipt.revision == owner.revision
                                && receipt.roster_revision == owner.roster_revision
                                && id != &owner.owner
                                && eligible
                                && crate::control_plane::hub_ops::check_machine_eligibility(
                                    &snapshot, id,
                                )
                                .is_ok()
                            {
                                ids.push(id.clone());
                            }
                        }
                        Some(ids)
                    });
                    ready = targets.flatten().unwrap_or_default();
                    ready.sort();
                    ready.dedup();
                    ready.truncate(64);
                }
                if let Some(control) = &mut snapshot.control_plane {
                    control.switchable_node_ids = Some(ready);
                }
            }
        }
        Some(Ok(snapshot))
    }

    pub(super) fn fleet_usage_rows(
        &self,
    ) -> Option<Result<Vec<goat2_contracts::FleetMachineUsage>, String>> {
        let machine = match self.fleet_machine()? {
            Ok(machine) => machine,
            Err(reason) => return Some(Err(reason)),
        };
        // This machine from its own providers list (account keys filled by the providers
        // module), the others from their last mesh status (no new connection).
        let local = self
            .inner
            .providers
            .current()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entry| {
                Some(goat2_contracts::FleetProviderUsage {
                    instance_id: entry.instance_id.as_str().to_owned(),
                    driver: entry.driver,
                    display_name: entry.display_name,
                    usage: entry.usage?,
                })
            });
        let mut machines: Vec<_> = goat2_fleet::usage::machine_usage(
            machine.clone(),
            goat2_contracts::MachineState::Online,
            None,
            local,
        )
        .into_iter()
        .collect();
        if let Some(links) = self.inner.mesh.pen_links_expect() {
            machines.extend(
                links
                    .fleet_usage_machines()
                    .into_iter()
                    .filter(|remote| remote.machine.node_id != machine.node_id),
            );
        }
        machines.sort_by(|a, b| a.machine.node_id.cmp(&b.machine.node_id));
        Some(Ok(machines))
    }

    /// This machine as the fleet feeds show it: named by the machine name chosen in Pen (#5795).
    pub fn fleet_machine(&self) -> Option<Result<goat2_contracts::MachineRef, String>> {
        let machine = self.inner.mesh.machine().get()?.clone();
        Some(machine.map(|m| self.inner.mesh.machine_name().name(m)))
    }

    /// Shows a Pen read's chosen machine name (taken under `ticket`) on the fleet rows; open fleet feeds wake on a change.
    pub(crate) fn note_machine_identity(&self, ticket: u64, chosen: Option<Option<String>>) {
        if self.inner.mesh.machine_name().apply(ticket, chosen) {
            self.inner.sched.touch();
        }
    }
}
