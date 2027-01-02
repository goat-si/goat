//! Paired-host re-pairing generation migration for active session proxies and returning-client
//! stopped-while-away deltas, wired into [`PenLinks`].

use goat2_host_peer::pairing_migration::{
    ActiveSessionProxy, HostTrustStatus, MigrationError, MigrationReport, StoppedAwayDelta,
    StoppedResourceKind,
};

use super::*;

fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl PenLinks {
    fn is_revoked_in_peer_access(&self, device_id: &str, pen_node_id: Option<&str>) -> bool {
        let access = self
            .peer_access
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(access) = access else {
            return false;
        };
        access.is_revoked(device_id) || pen_node_id.is_some_and(|node| access.is_revoked(node))
    }

    /// Register an active session proxy bound to `(device_id, pairing_generation)`.
    pub fn register_active_session_proxy(
        &self,
        proxy_id: impl Into<String>,
        device_id: impl Into<String>,
        pairing_generation: u64,
    ) -> ActiveSessionProxy {
        self.session_proxies
            .register_proxy(proxy_id, device_id, pairing_generation)
    }

    /// Remove a tracked active session proxy.
    pub fn remove_active_session_proxy(&self, proxy_id: &str) -> Option<ActiveSessionProxy> {
        self.session_proxies.remove_proxy(proxy_id)
    }

    /// Inspect a tracked session proxy.
    pub fn session_proxy(&self, proxy_id: &str) -> Option<ActiveSessionProxy> {
        self.session_proxies.proxy(proxy_id)
    }

    /// Current trust status of `device_id` in the session proxy tracker.
    pub fn session_proxy_host_status(&self, device_id: &str) -> Option<HostTrustStatus> {
        self.session_proxies.host_status(device_id)
    }

    /// Block active session proxies of `device_id` that belong to a generation older than
    /// `expected_generation` (for example while a host is mid-re-pair).
    pub fn block_stale_session_proxies(&self, device_id: &str, expected_generation: u64) -> usize {
        self.session_proxies
            .block_stale_proxies(device_id, expected_generation)
    }

    /// Mark `device_id` revoked so its active session proxies fail closed and can never be
    /// unblocked by a generation bump.
    pub fn revoke_session_proxy_host(&self, device_id: &str) -> usize {
        self.session_proxies.revoke_host(device_id, unix_ms_now())
    }

    /// Mark `device_id` forgotten when its binding is dropped (`forget_machine`).
    pub(super) fn forget_session_proxy_host(&self, device_id: &str) -> usize {
        self.session_proxies.forget_host(device_id, unix_ms_now())
    }

    /// Re-pair `device_id` to `new_generation` and migrate its blocked active session proxies,
    /// failing closed if `device_id` (or its bound Pen node) is revoked or forgotten.
    pub fn re_pair_device_generation(
        &self,
        device_id: &str,
        new_generation: u64,
    ) -> Result<MigrationReport, MigrationError> {
        let bound_node = self.bindings.node_of(device_id);
        let revoked = self.is_revoked_in_peer_access(device_id, bound_node.as_deref());
        self.session_proxies
            .migrate_on_repair(device_id, new_generation, revoked)
    }

    /// Called by [`PenLinks::trust`] BEFORE rebinding a re-paired device to `pen_node`:
    /// rejects a revoked candidate `pen_node` without harming a valid holder, then checks
    /// `device_id` and `former_node`, bumps pairing generation, and migrates blocked active
    /// session proxies.
    pub(super) fn migrate_proxies_after_trust(
        &self,
        device_id: &str,
        former_node: Option<&str>,
        pen_node: &str,
    ) -> Result<MigrationReport, MigrationError> {
        let candidate_revoked = self
            .peer_access
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|access| access.is_revoked(pen_node));
        if candidate_revoked {
            return Err(MigrationError::HostRevoked {
                host_id: pen_node.to_owned(),
            });
        }
        let holder_revoked = self.is_revoked_in_peer_access(device_id, former_node);
        let next_gen = match self.session_proxies.host_status(device_id) {
            Some(HostTrustStatus::Paired { generation }) => generation.saturating_add(1),
            _ => 1,
        };
        self.session_proxies
            .migrate_on_repair(device_id, next_gen, holder_revoked)
    }

    /// Last acknowledged returning-client `(epoch, seq)` cursor for `device_id`.
    pub fn stopped_away_cursor_with_epoch(&self, device_id: &str) -> (Option<u64>, u64) {
        self.session_proxies
            .client_stopped_cursor_with_epoch(device_id)
    }

    /// Last acknowledged returning-client stopped-while-away cursor for `device_id`.
    pub fn stopped_away_cursor(&self, device_id: &str) -> u64 {
        self.session_proxies.client_stopped_cursor(device_id)
    }

    /// Ingest a `StoppedAwayDelta` returned on mux reconnect from `device_id`.
    pub fn ingest_stopped_away_delta(&self, device_id: &str, delta: &StoppedAwayDelta) -> usize {
        self.session_proxies
            .ingest_remote_stopped_delta(device_id, delta)
    }

    /// Record a remote session that stopped while clients were disconnected.
    pub fn record_stopped_remote_session(
        &self,
        host_id: impl Into<String>,
        session_id: impl Into<String>,
        reason: Option<String>,
    ) -> u64 {
        self.session_proxies.record_stopped_remote(
            StoppedResourceKind::Session,
            host_id,
            session_id,
            unix_ms_now(),
            reason,
        )
    }

    /// Record a remote terminal that stopped while clients were disconnected.
    pub fn record_stopped_remote_terminal(
        &self,
        host_id: impl Into<String>,
        terminal_id: impl Into<String>,
        reason: Option<String>,
    ) -> u64 {
        self.session_proxies.record_stopped_remote(
            StoppedResourceKind::Terminal,
            host_id,
            terminal_id,
            unix_ms_now(),
            reason,
        )
    }

    /// Incarnation epoch of this host's stopped-while-away log.
    pub fn stopped_away_epoch(&self) -> u64 {
        self.session_proxies.stopped_epoch()
    }

    /// Returning-client delta listing remote sessions and terminals stopped after
    /// `(since_epoch, since_seq)`, replaying all retained entries when the epoch changed.
    pub fn stopped_away_delta_since(
        &self,
        since_epoch: Option<u64>,
        since_seq: u64,
        host_filter: Option<&str>,
    ) -> StoppedAwayDelta {
        self.session_proxies
            .stopped_away_delta_for_epoch(since_epoch, since_seq, host_filter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws::peer::PeerAccess;
    use goat2_host_peer::pairing_migration::ProxyBlockState;

    const NODE_OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const NODE_NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    const NODE_REVOKED: &str = "cccccccccccccccccccccccccc";
    const NODE_FORGOTTEN: &str = "dddddddddddddddddddddddddd";
    const NOW: &str = "2027-01-01T00:00:00Z";

    struct PendingTransport;
    impl PeerTransport for PendingTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn trust_repair_migrates_active_proxies_without_unblocking_revoked_or_forgotten_peers() {
        let bindings = Arc::new(Bindings::in_memory());
        bindings
            .check_and_bind("dev-repair", NODE_OLD, NOW)
            .unwrap();
        bindings
            .check_and_bind("dev-revoked", NODE_REVOKED, NOW)
            .unwrap();
        bindings
            .check_and_bind("dev-forgotten", NODE_FORGOTTEN, NOW)
            .unwrap();
        let alerts = Arc::new(IdentityAlerts::default());
        let pen = PenLinks::with_transport(
            Arc::new(PendingTransport),
            "self-node".into(),
            RemoteLinks::new(),
            bindings,
            alerts.clone(),
            None,
        );
        let access = PeerAccess::new("self-node");
        access.set_members(std::collections::BTreeSet::from([
            "self-node".to_owned(),
            NODE_OLD.to_owned(),
            NODE_NEW.to_owned(),
            NODE_REVOKED.to_owned(),
            NODE_FORGOTTEN.to_owned(),
        ]));
        access.revoke_member(NODE_REVOKED);
        pen.set_peer_access(access);

        pen.register_active_session_proxy("device:dev-repair", "dev-repair", 1);
        pen.register_active_session_proxy("px-repair", "dev-repair", 1);
        pen.register_active_session_proxy("px-revoked", "dev-revoked", 1);
        pen.register_active_session_proxy("px-forgotten", "dev-forgotten", 1);

        // Block dev-repair on stale generation, revoke dev-revoked, forget dev-forgotten.
        assert_eq!(pen.block_stale_session_proxies("dev-repair", 2), 2);
        assert_eq!(pen.revoke_session_proxy_host("dev-revoked"), 1);
        assert!(pen.forget("dev-forgotten"));

        assert!(!pen.session_proxy("px-repair").unwrap().state.is_active());
        assert_eq!(
            pen.session_proxy("px-revoked").unwrap().state,
            ProxyBlockState::BlockedRevoked
        );
        assert_eq!(
            pen.session_proxy("px-forgotten").unwrap().state,
            ProxyBlockState::BlockedForgotten
        );

        // Raise identity alert for NODE_NEW claiming dev-repair, then trust (re-pair).
        alerts.raise(
            NODE_NEW,
            "dev-repair",
            Refusal::DeviceHeld {
                holder: NODE_OLD.to_owned(),
            },
            None,
        );
        assert_eq!(pen.trust(NODE_NEW, "dev-repair"), Trust::Done);

        let migrated = pen.session_proxy("px-repair").unwrap();
        assert_eq!(migrated.state, ProxyBlockState::Active);
        assert_eq!(migrated.pairing_generation, 2);
        let migrated_dev = pen.session_proxy("device:dev-repair").unwrap();
        assert_eq!(migrated_dev.state, ProxyBlockState::Active);
        assert_eq!(migrated_dev.pairing_generation, 2);

        // A revoked candidate claiming a valid holder fails closed WITHOUT revoking the valid holder.
        alerts.raise(
            NODE_REVOKED,
            "dev-repair",
            Refusal::DeviceHeld {
                holder: NODE_NEW.to_owned(),
            },
            None,
        );
        assert_eq!(pen.trust(NODE_REVOKED, "dev-repair"), Trust::Changed);
        assert_eq!(
            pen.bindings.node_of("dev-repair").as_deref(),
            Some(NODE_NEW)
        );
        assert_eq!(
            pen.session_proxy("px-repair").unwrap().state,
            ProxyBlockState::Active
        );

        // Revoked and forgotten peers remain strictly blocked and refuse trust + generation migration.
        alerts.raise(
            NODE_NEW,
            "dev-revoked",
            Refusal::DeviceHeld {
                holder: NODE_REVOKED.to_owned(),
            },
            None,
        );
        assert_eq!(pen.trust(NODE_NEW, "dev-revoked"), Trust::Changed);
        assert_eq!(
            pen.bindings.node_of("dev-revoked").as_deref(),
            Some(NODE_REVOKED)
        );
        assert_eq!(
            pen.session_proxy("px-revoked").unwrap().state,
            ProxyBlockState::BlockedRevoked
        );
        assert_eq!(
            pen.session_proxy("px-forgotten").unwrap().state,
            ProxyBlockState::BlockedForgotten
        );
        assert!(matches!(
            pen.re_pair_device_generation("dev-revoked", 2),
            Err(MigrationError::HostRevoked { .. })
        ));
        assert!(matches!(
            pen.re_pair_device_generation("dev-forgotten", 2),
            Err(MigrationError::HostForgotten { .. })
        ));

        // Returning client cursor + delta ingestion records stopped remote sessions and terminals.
        let cursor = pen.record_stopped_remote_session("dev-repair", "sess-old", None);
        let mk = |seq, kind, resource_id: &str| {
            goat2_host_peer::pairing_migration::StoppedRemoteResource {
                seq,
                kind,
                host_id: "dev-repair".to_owned(),
                resource_id: resource_id.to_owned(),
                stopped_at_ms: seq * 100,
                reason: Some("stopped".to_owned()),
            }
        };
        let incoming = StoppedAwayDelta {
            epoch: 1,
            since_seq: 0,
            latest_seq: 2,
            truncated: false,
            stopped: vec![
                mk(1, StoppedResourceKind::Session, "sess-away"),
                mk(2, StoppedResourceKind::Terminal, "term-away"),
            ],
        };
        assert_eq!(pen.ingest_stopped_away_delta("dev-repair", &incoming), 2);
        assert_eq!(pen.stopped_away_cursor("dev-repair"), 2);
        let delta = pen.stopped_away_delta_since(
            Some(pen.stopped_away_epoch()),
            cursor,
            Some("dev-repair"),
        );
        assert_eq!(delta.stopped.len(), 2);
        assert_eq!(delta.stopped[0].kind, StoppedResourceKind::Session);
        assert_eq!(delta.stopped[0].resource_id, "sess-away");
        assert_eq!(delta.stopped[1].kind, StoppedResourceKind::Terminal);
        assert_eq!(delta.stopped[1].resource_id, "term-away");
        let stale_epoch_replay = pen.stopped_away_delta_since(
            Some(pen.stopped_away_epoch().saturating_sub(1)),
            2,
            Some("dev-repair"),
        );
        assert!(stale_epoch_replay.truncated);
        assert_eq!(stale_epoch_replay.stopped.len(), 3);
        pen.stop();
    }
}
