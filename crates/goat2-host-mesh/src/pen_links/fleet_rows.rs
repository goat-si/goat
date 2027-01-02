//! Fleet relay usage and machine rows, forget and trust.

use super::*;

impl PenLinks {
    /// Project all bound current mesh members into [FleetMachine] entries for `FleetSnapshot`.
    /// The local Pen report is filtered against current members and bindings on every read.
    pub fn fleet_relay_usage(&self) -> Option<goat2_contracts::FleetRelayUsage> {
        if self.stopped.load(Ordering::SeqCst) {
            return None;
        }
        let members = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let report = self
            .relay_day_bytes
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let by_device = report
            .as_ref()?
            .iter()
            .filter_map(|(node, bytes)| {
                if !members.contains_key(node) || self.alerts.claimed(node).is_some() {
                    return None;
                }
                self.bindings.device_of(node).map(|device| (device, *bytes))
            })
            .collect();
        goat2_fleet::fleet_relay_usage(by_device)
    }

    pub fn fleet_machines(&self) -> Vec<FleetMachine> {
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let mut machines = Vec::new();
        for (node_id, m) in held.iter() {
            let Some(device_id) = self.bindings.device_of(node_id) else {
                continue;
            };
            let name = if m.info.name.trim().is_empty() {
                m.last_hello
                    .as_ref()
                    .map(|h| h.machine.name.clone())
                    .unwrap_or_else(|| device_id.clone())
            } else {
                m.info.name.clone()
            };
            let Some(machine) = goat2_fleet::machine_ref(&device_id, &name) else {
                continue;
            };
            let has_link = self.links.has_link(&device_id);
            let connected = m.connected && has_link;
            let state = if connected {
                MachineState::Online
            } else if m.version_mismatch {
                MachineState::UpdateNeeded
            } else if has_link {
                // Wanted/subscribed link: stay Online during initial attach while Pen sees the
                // machine online and no dial failure/disconnect occurred; once unreachable or
                // Pen-offline, report Offline (avoids Online -> Offline flash on attach).
                if m.info.online && !m.host_unreachable {
                    MachineState::Online
                } else {
                    MachineState::Offline
                }
            } else if m.host_unreachable {
                // Unlinked peer whose GOAT host failed to answer (dropped link or failed dial/status):
                // report `goat_off` when Pen still sees the machine online, never `online` with stale counters.
                if m.info.online {
                    MachineState::GoatOff
                } else {
                    MachineState::Offline
                }
            } else if m.info.online {
                MachineState::Online
            } else {
                MachineState::Offline
            };
            let version = m
                .last_status
                .as_ref()
                .map(|s| s.server_version.clone())
                .or_else(|| m.last_hello.as_ref().map(|h| h.hello.host_version.clone()));
            let sample = m.last_status.as_ref().and_then(|s| s.sample.clone());
            let work = m.last_status.as_ref().and_then(|s| s.work.clone());
            // Without a link the numbers are a last-known record, unless Pen sees the machine online and its own
            // status arrived within LIVE_STATUS_FOR (the unlinked probe asks every 15 s while someone looks): such a
            // machine is live, linked or not (#5517: a newly joined machine read "last known" until machine.connect).
            let live_unlinked = state == MachineState::Online
                && m.last_status_at
                    .is_some_and(|at| at.elapsed() < LIVE_STATUS_FOR);
            let cached = (!connected && !live_unlinked && (sample.is_some() || work.is_some()))
                .then_some(true);
            // Only a path Pen named counts: a link whose pipe wrote no path line (Pen older than 1.9) shows no path,
            // never "direct" (GOAT 1 said "route not confirmed", HubLinkLines.tsx:26 @ 916b5ccc1b2).
            let (path, direct_route) = if connected {
                self.active_route_for_node(node_id)
            } else {
                (None, None)
            };
            // Heads only for a machine shown online: a machine that went away keeps no running rows.
            let live_heads = (state == MachineState::Online)
                .then(|| self.live_heads_of(&device_id))
                .flatten();
            machines.push(FleetMachine {
                status: MachineStatus {
                    link: Some(if self.machine_enabled(&device_id) == Some(true) {
                        m.link_status.clone().unwrap_or_else(idle_link_status)
                    } else {
                        idle_link_status()
                    }),
                    enabled: self.machine_enabled(&device_id),
                    hidden: self.machine_hidden(&device_id).then_some(true),
                    machine,
                    state,
                    path,
                    direct_route,
                    last_seen_at: m.last_seen_at.clone(),
                    version,
                },
                sample,
                cached,
                work,
                live_heads,
                pen_node_id: Some(node_id.clone()),
            });
        }
        machines.sort_by(|a, b| a.status.machine.node_id.cmp(&b.status.machine.node_id));
        machines
    }

    /// Every bound machine's provider limits from its last status (lane goat2_p6_fleet_usage):
    /// the readings the unlinked probe and the status monitor already fetch every 15 s, so this
    /// opens no connection. State and last-seen as [Self::fleet_machines] shows them; a machine
    /// whose last status has no provider reading is left out. Sorted by node id.
    pub fn fleet_usage_machines(&self) -> Vec<goat2_contracts::FleetMachineUsage> {
        let mut providers: HashMap<String, Vec<goat2_contracts::FleetProviderUsage>> = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            held.iter()
                .filter_map(|(node_id, m)| {
                    let device_id = self.bindings.device_of(node_id)?;
                    let status = m.last_status.as_ref()?;
                    let readings = status
                        .providers
                        .iter()
                        .filter_map(|p| {
                            Some(goat2_contracts::FleetProviderUsage {
                                instance_id: p.instance_id.clone(),
                                driver: p.driver.clone(),
                                display_name: p.display_name.clone(),
                                usage: p.usage.clone()?,
                            })
                        })
                        .collect();
                    Some((device_id, readings))
                })
                .collect()
        };
        self.fleet_machines()
            .into_iter()
            .filter_map(|machine| {
                let readings = providers.remove(&machine.status.machine.node_id)?;
                goat2_fleet::usage::machine_usage(
                    machine.status.machine,
                    machine.status.state,
                    machine.status.last_seen_at,
                    readings,
                )
            })
            .collect()
    }

    /// forget_machine: a bound device id drops its binding and link (its cards go with one scoped reset); only its own
    /// node may bind it again for [FORGET_HOLD], which its next hello does. Never moves a device id to another node.
    /// False when no such device id is bound.
    pub fn forget(self: &Arc<Self>, device: &str) -> bool {
        self.forget_checked(device, None)
    }

    /// Like [Self::forget], atomically verifying under `reconcile_lock` that `device` is still
    /// bound to `expected_pen_node_id` before removing its binding.
    pub fn forget_for_node(self: &Arc<Self>, device: &str, expected_pen_node_id: &str) -> bool {
        self.forget_checked(device, Some(expected_pen_node_id))
    }

    fn forget_checked(self: &Arc<Self>, device: &str, expected_pen_node_id: Option<&str>) -> bool {
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return false;
            }
            if let Some(expected) = expected_pen_node_id
                && self.bindings.node_of(device).as_deref() != Some(expected)
            {
                return false;
            }
            let Some(node) = self.bindings.forget_device(device) else {
                return false;
            };
            self.forget_session_proxy_host(device);
            self.links.remove(device);
            self.forget_live_heads(device);
            self.close_mux_peer(&node);
            {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(&node) {
                    m.link_gen = self.next_gen();
                    m.link_status = None;
                    m.connected = false;
                    m.last_hello = None;
                    m.last_status = None;
                    m.version_mismatch = false;
                    m.host_unreachable = false;
                    m.reachability_seq = self.next_gen();
                    if let Some(st) = m.status_task.take() {
                        st.abort();
                    }
                }
            }
            self.record_connection_disconnected(&node);
            self.restart_members(&[node.as_str()]);
            self.reconcile_links_locked();
        }
        self.notify_change();
        true
    }

    /// trust_machine: bind the device id the person saw to the refused node, if that is still what the node claims
    /// and the device id is still bound to another node (else Changed; NoAlert without an alert for the node).
    pub fn trust(self: &Arc<Self>, pen_node: &str, device: &str) -> Trust {
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return Trust::Changed;
            }
            let Some(claimed) = self.alerts.claimed(pen_node) else {
                return Trust::NoAlert;
            };
            let holder = self.bindings.node_of(device);
            if claimed != device || holder.is_none() || holder.as_deref() == Some(pen_node) {
                return Trust::Changed;
            }
            let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            if self
                .migrate_proxies_after_trust(device, holder.as_deref(), pen_node)
                .is_err()
            {
                return Trust::Changed;
            }
            self.bindings.rebind(device, pen_node, &now);
            self.alerts.clear(pen_node);
            self.links.remove(device);
            self.close_mux_peer(pen_node);
            if let Some(former) = holder.as_deref() {
                self.close_mux_peer(former);
                {
                    let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                    for id in [pen_node, former] {
                        if let Some(m) = held.get_mut(id) {
                            m.link_gen = self.next_gen();
                            m.link_status = None;
                            m.connected = false;
                            m.last_status = None;
                            m.version_mismatch = false;
                            m.host_unreachable = false;
                            m.reachability_seq = self.next_gen();
                            if let Some(st) = m.status_task.take() {
                                st.abort();
                            }
                        }
                    }
                }
                self.record_connection_disconnected(pen_node);
                self.record_connection_disconnected(former);
                self.restart_members(&[pen_node, former]);
            }
            self.reconcile_links_locked();
        }
        self.notify_change();
        Trust::Done
    }

    /// Build fail-closed tailnet fleet-matching hints for all bound remote members (strictly excluding
    /// `self_device_id`), combining cached `PeerHostStatus` Tailscale metadata with host-internal SSH
    /// config alias targets.
    pub fn tailnet_match_hints(
        &self,
        self_device_id: Option<&str>,
        ssh_aliases: &std::collections::BTreeMap<String, Vec<String>>,
    ) -> Vec<crate::tailnet::FleetMemberMatchHint> {
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let mut hints = Vec::new();
        for (node_id, m) in held.iter() {
            let Some(device_id) = self.bindings.device_of(node_id) else {
                continue;
            };
            if self_device_id == Some(device_id.as_str()) {
                continue;
            }
            let pen_name = if m.info.name.trim().is_empty() {
                m.last_hello
                    .as_ref()
                    .map(|h| h.machine.name.clone())
                    .unwrap_or_else(|| device_id.clone())
            } else {
                m.info.name.clone()
            };
            let tailscale_ips = m
                .last_status
                .as_ref()
                .and_then(|s| s.tailscale_ipv4.as_deref())
                .and_then(|s| s.parse::<std::net::IpAddr>().ok())
                .into_iter()
                .collect();
            let tailscale_dns_name = m
                .last_status
                .as_ref()
                .and_then(|s| s.tailscale_dns_name.clone());
            let ssh_hostnames = ssh_aliases
                .get(&pen_name.to_ascii_lowercase())
                .cloned()
                .unwrap_or_default();
            hints.push(crate::tailnet::FleetMemberMatchHint {
                device_id,
                pen_name,
                tailscale_ips,
                tailscale_dns_name,
                ssh_hostnames,
            });
        }
        hints
    }
}

#[cfg(test)]
mod p1_fleet_flash_tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const T: &str = "2026-12-29T00:00:00Z";

    struct PendingTransport;
    impl PeerTransport for PendingTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn attaching_link_to_online_peer_does_not_flash_offline_until_dial_fails() {
        let bindings = Arc::new(Bindings::in_memory());
        bindings.check_and_bind("device-a", A, T).unwrap();
        let pen = PenLinks::with_transport(
            Arc::new(PendingTransport),
            "self".into(),
            RemoteLinks::new(),
            bindings,
            Arc::new(IdentityAlerts::default()),
            None,
        );
        pen.sync(&[SnapshotMember {
            node_id: A.into(),
            noise_pub: "x".into(),
            name: "Peer A".into(),
            online: true,
        }]);
        assert_eq!(pen.fleet_machines()[0].status.state, MachineState::Online);

        // Attaching a card link (Focus/Visible) while Pen sees the peer online and no dial
        // failure occurred must NOT flash Online -> Offline.
        pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus)
            .unwrap();
        assert!(pen.links.has_link("device-a"));
        assert_eq!(
            pen.fleet_machines()[0].status.state,
            MachineState::Online,
            "attaching a link to an online peer must not flash Offline"
        );

        // Once an actual dial failure occurs, state transitions to Offline.
        let link_gen = pen.members.lock().unwrap().get(A).unwrap().link_gen;
        pen.on_card_unreachable(A, "device-a", link_gen);
        assert_eq!(pen.fleet_machines()[0].status.state, MachineState::Offline);

        // Once connected, a planned refill keeps connected=true until replacement dial fails.
        let conn_gen = pen
            .on_link_connected(
                A,
                "device-a",
                link_gen,
                PeerHello {
                    hello: goat2_contracts::MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec!["cards".into()],
                        host_version: "1".into(),
                    },
                    machine: MachineRef {
                        node_id: "device-a".into(),
                        name: "Peer A".into(),
                    },
                },
            )
            .expect("connects");
        assert!(conn_gen > 0);
        assert_eq!(pen.fleet_machines()[0].status.state, MachineState::Online);
        pen.on_replacing_open_failed(A, "device-a", link_gen);
        assert_eq!(pen.fleet_machines()[0].status.state, MachineState::Offline);
        pen.stop();
    }
}
