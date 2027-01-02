//! Relay uplink loss: a member link pinned on a relay whose uplink went down dials again.

use super::*;

/// A relay URL as the snapshot and a pipe's path line may each spell it: lowercase, no trailing slash.
pub(super) fn relay_key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

impl PenLinks {
    /// The members whose card link's recorded path is one of the `lost` relays.
    fn links_on_relays(&self, lost: &HashSet<String>) -> Vec<String> {
        self.relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|(_, e)| {
                e.active_path == Some(MachinePath::Relay)
                    && e.active_relay_url
                        .as_deref()
                        .is_some_and(|u| lost.contains(&relay_key(u)))
            })
            .map(|(node, _)| node.clone())
            .collect()
    }

    /// The relays in lost no longer have an uplink (the node's snapshot shows them connecting, replaced or gone): every
    /// member whose card link currently runs through one of them is detached and attached again at once (cards and
    /// cursor kept), and its pooled multiplexed stream closed, so it redials over a live relay or a direct path
    /// instead of sitting on a dead one until the silence timeout. Links on other relays or direct are untouched.
    /// Returns the retired members' Pen node ids.
    pub fn retire_links_on_lost_relays(self: &Arc<Self>, lost: &[String]) -> Vec<String> {
        let lost_urls: Vec<String> = lost
            .iter()
            .filter(|u| !u.trim().is_empty())
            .cloned()
            .collect();
        let lost: HashSet<String> = lost_urls.iter().map(|u| relay_key(u)).collect();
        if lost.is_empty() {
            return Vec::new();
        }
        // Always record uplink loss in the leaf-locked relay health scorer even if no link was
        // actively pinned on the lost relay yet, so subsequent ranking demotes it immediately.
        {
            let now_ms = self.relay_now_ms();
            let mut health = self.relay_health.lock().unwrap_or_else(|p| p.into_inner());
            for url in &lost_urls {
                health.record_uplink_lost(url, now_ms);
            }
        }
        self.publish_relay_health();
        // A first read without the lock only skips the lock when nothing runs on a lost relay.
        if self.links_on_relays(&lost).is_empty() {
            return Vec::new();
        }
        #[cfg(test)]
        if let Some(hook) = self
            .retire_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            hook();
        }
        let mut retired: Vec<String> = Vec::new();
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return Vec::new();
            }
            // Read again under the lock (P15-9, A-Gate R1): a direct candidate that committed since the first read
            // recorded its path under this lock, and its promoted link is not on the lost relay any more.
            let on_lost = self.links_on_relays(&lost);
            let now = tokio::time::Instant::now();
            let mut to_detach: Vec<String> = Vec::new();
            {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                let mut waits = self.probe_waits();
                for node in &on_lost {
                    let Some(m) = held.get_mut(node) else {
                        continue;
                    };
                    let Some(device) = self.bindings.device_of(node) else {
                        continue;
                    };
                    if !self.links.has_link(&device) {
                        continue;
                    }
                    // Rate-limit repeated retires per node on flapping relays so a jittery relay
                    // cannot force continuous detach/reattach thundering-herd redials.
                    if !waits.allow_relay_retire(node, now) {
                        continue;
                    }
                    // a new link generation: callbacks from the pinned link change nothing
                    m.link_gen = self.next_gen();
                    m.link_status = None;
                    m.connected = false;
                    to_detach.push(device);
                    retired.push(node.clone());
                }
            }
            for node in &retired {
                self.record_connection_disconnected(node);
            }
            // Detached, not Left: the machine keeps its cards and cursor, and the reconcile below attaches it again
            for device in &to_detach {
                self.links.detach(device);
            }
            for node in &retired {
                self.close_mux_peer(node);
            }
            self.reconcile_links_locked();
        }
        if !retired.is_empty() {
            let next_relay = self.best_remaining_relay(&lost);
            {
                let now_ms = self.relay_now_ms();
                let mut health = self.relay_health.lock().unwrap_or_else(|p| p.into_inner());
                for url in &lost_urls {
                    health.record_failover(
                        url,
                        next_relay.as_deref(),
                        FailoverReason::UplinkLost,
                        now_ms,
                    );
                }
            }
            self.publish_relay_health();
            tracing::info!(target: "goat2_host_mesh::pen_links",
                members = retired.len(),
                "relay lost its uplink: links through it dial again"
            );
            self.notify_change();
        }
        retired
    }
}

#[cfg(test)]
#[path = "relay_uplink_tests.rs"]
mod tests;

#[cfg(test)]
mod p1_cooldown_tests {
    use super::*;
    use goat2_contracts::MeshHello;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const T: &str = "2026-12-29T00:00:00Z";

    struct PendingTransport;
    impl PeerTransport for PendingTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            Box::pin(std::future::pending())
        }
    }

    fn connect_on_relay(pen: &Arc<PenLinks>, relay: &str) {
        let link_gen = pen.members.lock().unwrap().get(A).unwrap().link_gen;
        let conn_gen = pen
            .on_link_connected(
                A,
                "device-a",
                link_gen,
                PeerHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec!["cards".into()],
                        host_version: "1".into(),
                    },
                    machine: MachineRef {
                        node_id: "device-a".into(),
                        name: "Peer".into(),
                    },
                },
            )
            .expect("connects");
        pen.on_link_path(A, link_gen, conn_gen, &PenPath::Relay(Some(relay.into())));
    }

    #[tokio::test(start_paused = true)]
    async fn flapping_relay_retires_are_rate_limited_per_node() {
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
            name: "Peer".into(),
            online: true,
        }]);
        pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus)
            .unwrap();
        connect_on_relay(&pen, "https://r1.example/");

        // First relay loss retires immediately.
        assert_eq!(
            pen.retire_links_on_lost_relays(&["https://r1.example".into()]),
            vec![A.to_owned()]
        );

        // Immediate reconnect on flapping relay -> second retire within 1s must be suppressed.
        // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
        tokio::time::sleep(Duration::from_secs(1)).await;
        connect_on_relay(&pen, "https://r1.example/");
        assert!(
            pen.retire_links_on_lost_relays(&["https://r1.example".into()])
                .is_empty(),
            "rapid flapping relay must not trigger an immediate repeat detach/attach storm"
        );

        // After cooldown elapses, a subsequent relay loss retires again.
        // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
        tokio::time::sleep(Duration::from_secs(15)).await;
        assert_eq!(
            pen.retire_links_on_lost_relays(&["https://r1.example".into()]),
            vec![A.to_owned()]
        );
        pen.stop();
    }
}
