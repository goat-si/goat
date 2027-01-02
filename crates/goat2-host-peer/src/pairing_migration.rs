//! Paired-host re-pairing generation migration for active session proxies and returning-client
//! stopped-while-away deltas for remote sessions and terminals.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic seed so each freshly created tracker gets a distinct non-zero incarnation epoch.
static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

fn fresh_epoch() -> u64 {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .max(1);
    let mut cur = NEXT_EPOCH.load(Ordering::SeqCst);
    loop {
        let next = cur.max(now_ms).saturating_add(1);
        match NEXT_EPOCH.compare_exchange(cur, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return next,
            Err(observed) => cur = observed,
        }
    }
}

/// Maximum stopped remote session/terminal entries retained for returning clients.
pub const MAX_STOPPED_AWAY_ENTRIES: usize = 1024;

/// Current trust lifecycle of a paired remote host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostTrustStatus {
    Paired { generation: u64 },
    Revoked { revoked_at_ms: u64 },
    Forgotten { forgotten_at_ms: u64 },
}

/// Forwarding status of one active remote session proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyBlockState {
    Active,
    BlockedStaleGeneration { expected_generation: u64 },
    BlockedRevoked,
    BlockedForgotten,
}

impl ProxyBlockState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }
}

/// One active remote session proxy tracked across host re-pairing generations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSessionProxy {
    pub proxy_id: String,
    pub host_id: String,
    pub pairing_generation: u64,
    pub state: ProxyBlockState,
}

/// Result of migrating a re-paired host's blocked active session proxies to a new generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub host_id: String,
    pub previous_generation: u64,
    pub new_generation: u64,
    pub migrated_proxy_ids: Vec<String>,
    pub still_blocked_proxy_ids: Vec<String>,
}

/// Why a pairing-generation migration was refused (fail-closed).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MigrationError {
    #[error("host {host_id} is revoked and cannot migrate session proxies")]
    HostRevoked { host_id: String },
    #[error("host {host_id} is forgotten and cannot migrate session proxies")]
    HostForgotten { host_id: String },
    #[error("pairing generation {requested} does not advance past current generation {current}")]
    StaleGeneration { current: u64, requested: u64 },
}

/// Kind of remote resource that stopped while a client was away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoppedResourceKind {
    Session,
    Terminal,
}

/// One remote session or terminal that stopped while a client was disconnected.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoppedRemoteResource {
    pub seq: u64,
    pub kind: StoppedResourceKind,
    pub host_id: String,
    pub resource_id: String,
    pub stopped_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Delta sent to a returning client listing remote sessions and terminals stopped since `since_seq`.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoppedAwayDelta {
    /// Monotonic incarnation epoch of the producer; advances on restart/re-pair so returning
    /// clients distinguish a sequence reset from a delayed stale response.
    #[serde(default)]
    pub epoch: u64,
    pub since_seq: u64,
    pub latest_seq: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stopped: Vec<StoppedRemoteResource>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Default)]
struct TrackerState {
    hosts: BTreeMap<String, HostTrustStatus>,
    proxies: BTreeMap<String, ActiveSessionProxy>,
    stopped_epoch: u64,
    stopped_seq: u64,
    stopped_log: VecDeque<StoppedRemoteResource>,
    /// Per-host acknowledged `(epoch, cursor)` for returning-client delta ingestion.
    client_cursors: BTreeMap<String, (u64, u64)>,
}

/// Tracks paired-host generations, active session proxies, revocation/forget blocks, and
/// stopped-while-away remote session/terminal deltas.
#[derive(Default)]
pub struct SessionProxyTracker {
    state: Mutex<TrackerState>,
}

impl SessionProxyTracker {
    pub fn new() -> Self {
        Self::with_epoch(fresh_epoch())
    }

    pub fn with_epoch(epoch: u64) -> Self {
        Self {
            state: Mutex::new(TrackerState {
                stopped_epoch: epoch.max(1),
                ..TrackerState::default()
            }),
        }
    }

    /// Incarnation epoch of this tracker's stopped-while-away log.
    pub fn stopped_epoch(&self) -> u64 {
        self.lock().stopped_epoch
    }

    /// Current pairing generation for `host_id`, or `1` if not yet paired.
    pub fn current_pairing_generation(&self, host_id: &str) -> u64 {
        match self.lock().hosts.get(host_id).copied() {
            Some(HostTrustStatus::Paired { generation }) => generation,
            _ => 1,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, TrackerState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Record or advance a paired host's generation (fails closed if revoked or forgotten).
    pub fn register_paired_host(&self, host_id: impl Into<String>, generation: u64) -> bool {
        let host_id = host_id.into();
        let mut st = self.lock();
        if matches!(
            st.hosts.get(&host_id),
            Some(HostTrustStatus::Revoked { .. } | HostTrustStatus::Forgotten { .. })
        ) {
            return false;
        }
        let next_gen = match st.hosts.get(&host_id) {
            Some(HostTrustStatus::Paired { generation: cur }) => (*cur).max(generation),
            _ => generation,
        };
        st.hosts.insert(
            host_id,
            HostTrustStatus::Paired {
                generation: next_gen,
            },
        );
        true
    }

    /// True when `host_id` is revoked or forgotten and must fail closed on forwarding/muxing.
    pub fn is_host_blocked(&self, host_id: &str) -> bool {
        matches!(
            self.lock().hosts.get(host_id),
            Some(HostTrustStatus::Revoked { .. } | HostTrustStatus::Forgotten { .. })
        )
    }

    /// Current trust status of `host_id`.
    pub fn host_status(&self, host_id: &str) -> Option<HostTrustStatus> {
        self.lock().hosts.get(host_id).copied()
    }

    /// Register an active session proxy bound to `(host_id, pairing_generation)`.
    pub fn register_proxy(
        &self,
        proxy_id: impl Into<String>,
        host_id: impl Into<String>,
        pairing_generation: u64,
    ) -> ActiveSessionProxy {
        let proxy_id = proxy_id.into();
        let host_id = host_id.into();
        let mut st = self.lock();
        let state = match st.hosts.get(&host_id).copied() {
            Some(HostTrustStatus::Revoked { .. }) => ProxyBlockState::BlockedRevoked,
            Some(HostTrustStatus::Forgotten { .. }) => ProxyBlockState::BlockedForgotten,
            Some(HostTrustStatus::Paired { generation }) if pairing_generation < generation => {
                ProxyBlockState::BlockedStaleGeneration {
                    expected_generation: generation,
                }
            }
            Some(HostTrustStatus::Paired { .. }) => ProxyBlockState::Active,
            None => {
                st.hosts.insert(
                    host_id.clone(),
                    HostTrustStatus::Paired {
                        generation: pairing_generation,
                    },
                );
                ProxyBlockState::Active
            }
        };
        let proxy = ActiveSessionProxy {
            proxy_id: proxy_id.clone(),
            host_id,
            pairing_generation,
            state,
        };
        st.proxies.insert(proxy_id, proxy.clone());
        proxy
    }

    /// Remove a session proxy once its session closes cleanly.
    pub fn remove_proxy(&self, proxy_id: &str) -> Option<ActiveSessionProxy> {
        self.lock().proxies.remove(proxy_id)
    }

    /// Inspect a tracked session proxy.
    pub fn proxy(&self, proxy_id: &str) -> Option<ActiveSessionProxy> {
        self.lock().proxies.get(proxy_id).cloned()
    }

    /// Block all active session proxies of `host_id` that lag behind `expected_generation`.
    pub fn block_stale_proxies(&self, host_id: &str, expected_generation: u64) -> usize {
        let mut st = self.lock();
        let mut count = 0usize;
        for proxy in st.proxies.values_mut().filter(|p| p.host_id == host_id) {
            if proxy.pairing_generation < expected_generation
                && matches!(
                    proxy.state,
                    ProxyBlockState::Active | ProxyBlockState::BlockedStaleGeneration { .. }
                )
            {
                proxy.state = ProxyBlockState::BlockedStaleGeneration {
                    expected_generation,
                };
                count += 1;
            }
        }
        count
    }

    /// Revoke `host_id`, fail-closing all of its active session proxies.
    pub fn revoke_host(&self, host_id: impl Into<String>, revoked_at_ms: u64) -> usize {
        let host_id = host_id.into();
        let mut st = self.lock();
        st.hosts
            .insert(host_id.clone(), HostTrustStatus::Revoked { revoked_at_ms });
        let mut blocked = 0usize;
        for proxy in st.proxies.values_mut().filter(|p| p.host_id == host_id) {
            proxy.state = ProxyBlockState::BlockedRevoked;
            blocked += 1;
        }
        blocked
    }

    /// Forget `host_id`, fail-closing all of its active session proxies until explicit re-trust.
    pub fn forget_host(&self, host_id: impl Into<String>, forgotten_at_ms: u64) -> usize {
        let host_id = host_id.into();
        let mut st = self.lock();
        if matches!(
            st.hosts.get(&host_id),
            Some(HostTrustStatus::Revoked { .. })
        ) {
            return 0;
        }
        st.hosts.insert(
            host_id.clone(),
            HostTrustStatus::Forgotten { forgotten_at_ms },
        );
        let mut blocked = 0usize;
        for proxy in st.proxies.values_mut().filter(|p| p.host_id == host_id) {
            if !matches!(proxy.state, ProxyBlockState::BlockedRevoked) {
                proxy.state = ProxyBlockState::BlockedForgotten;
                blocked += 1;
            }
        }
        blocked
    }

    /// Bump a paired host's pairing generation on re-pairing and migrate its active or
    /// stale-generation-blocked session proxies to `new_generation`, while strictly keeping
    /// revoked and forgotten hosts (and any revoked/forgotten proxies) blocked.
    pub fn migrate_on_repair(
        &self,
        host_id: &str,
        new_generation: u64,
        revoked_in_access: bool,
    ) -> Result<MigrationReport, MigrationError> {
        let mut st = self.lock();
        if revoked_in_access
            || matches!(st.hosts.get(host_id), Some(HostTrustStatus::Revoked { .. }))
        {
            if !matches!(st.hosts.get(host_id), Some(HostTrustStatus::Revoked { .. })) {
                st.hosts.insert(
                    host_id.to_owned(),
                    HostTrustStatus::Revoked { revoked_at_ms: 0 },
                );
            }
            for proxy in st.proxies.values_mut().filter(|p| p.host_id == host_id) {
                proxy.state = ProxyBlockState::BlockedRevoked;
            }
            return Err(MigrationError::HostRevoked {
                host_id: host_id.to_owned(),
            });
        }
        if matches!(
            st.hosts.get(host_id),
            Some(HostTrustStatus::Forgotten { .. })
        ) {
            for proxy in st.proxies.values_mut().filter(|p| p.host_id == host_id) {
                if !matches!(proxy.state, ProxyBlockState::BlockedRevoked) {
                    proxy.state = ProxyBlockState::BlockedForgotten;
                }
            }
            return Err(MigrationError::HostForgotten {
                host_id: host_id.to_owned(),
            });
        }
        let previous_generation = match st.hosts.get(host_id).copied() {
            Some(HostTrustStatus::Paired { generation }) => generation,
            _ => 0,
        };
        if new_generation <= previous_generation {
            return Err(MigrationError::StaleGeneration {
                current: previous_generation,
                requested: new_generation,
            });
        }
        st.hosts.insert(
            host_id.to_owned(),
            HostTrustStatus::Paired {
                generation: new_generation,
            },
        );
        // Reset returning-client cursor on re-pair so post-repair deltas are never filtered out.
        st.client_cursors.remove(host_id);
        let mut migrated_proxy_ids = Vec::new();
        let mut still_blocked_proxy_ids = Vec::new();
        for proxy in st.proxies.values_mut().filter(|p| p.host_id == host_id) {
            match proxy.state {
                ProxyBlockState::Active => {
                    proxy.pairing_generation = new_generation;
                    migrated_proxy_ids.push(proxy.proxy_id.clone());
                }
                ProxyBlockState::BlockedStaleGeneration {
                    expected_generation,
                } if new_generation >= expected_generation => {
                    proxy.pairing_generation = new_generation;
                    proxy.state = ProxyBlockState::Active;
                    migrated_proxy_ids.push(proxy.proxy_id.clone());
                }
                ProxyBlockState::BlockedStaleGeneration { .. }
                | ProxyBlockState::BlockedRevoked
                | ProxyBlockState::BlockedForgotten => {
                    still_blocked_proxy_ids.push(proxy.proxy_id.clone());
                }
            }
        }
        Ok(MigrationReport {
            host_id: host_id.to_owned(),
            previous_generation,
            new_generation,
            migrated_proxy_ids,
            still_blocked_proxy_ids,
        })
    }

    /// Record a remote session or terminal that stopped while clients were away.
    pub fn record_stopped_remote(
        &self,
        kind: StoppedResourceKind,
        host_id: impl Into<String>,
        resource_id: impl Into<String>,
        stopped_at_ms: u64,
        reason: Option<String>,
    ) -> u64 {
        let mut st = self.lock();
        st.stopped_seq = st.stopped_seq.saturating_add(1);
        let seq = st.stopped_seq;
        while st.stopped_log.len() >= MAX_STOPPED_AWAY_ENTRIES {
            st.stopped_log.pop_front();
        }
        st.stopped_log.push_back(StoppedRemoteResource {
            seq,
            kind,
            host_id: host_id.into(),
            resource_id: resource_id.into(),
            stopped_at_ms,
            reason,
        });
        seq
    }

    /// Current stopped-while-away sequence cursor.
    pub fn latest_stopped_seq(&self) -> u64 {
        self.lock().stopped_seq
    }

    /// Last acknowledged `(epoch, seq)` cursor received from remote `host_id`.
    pub fn client_stopped_cursor_with_epoch(&self, host_id: &str) -> (Option<u64>, u64) {
        match self.lock().client_cursors.get(host_id).copied() {
            Some((epoch, seq)) if epoch > 0 => (Some(epoch), seq),
            Some((_, seq)) => (None, seq),
            None => (None, 0),
        }
    }

    /// Last acknowledged stopped-while-away sequence cursor received from remote `host_id`.
    pub fn client_stopped_cursor(&self, host_id: &str) -> u64 {
        self.client_stopped_cursor_with_epoch(host_id).1
    }

    /// Ingest a returning-client `StoppedAwayDelta` received over mux from `host_id`.
    /// Discards superseded/delayed responses from an older `(epoch, cursor)`, never rolls back
    /// the cursor within the same epoch (even on `truncated`), and recovers cleanly on a higher
    /// producer `epoch`.
    pub fn ingest_remote_stopped_delta(&self, host_id: &str, delta: &StoppedAwayDelta) -> usize {
        let mut st = self.lock();
        let (cur_epoch, cur_seq) = st.client_cursors.get(host_id).copied().unwrap_or((0, 0));
        if delta.epoch < cur_epoch {
            return 0;
        }
        let new_epoch = delta.epoch > cur_epoch;
        let max_seen = delta
            .latest_seq
            .max(delta.stopped.iter().map(|e| e.seq).max().unwrap_or(0));
        if !new_epoch && max_seen <= cur_seq {
            return 0;
        }
        let effective_prev = if new_epoch { 0 } else { cur_seq };
        let mut added = 0usize;
        for entry in &delta.stopped {
            if entry.seq <= effective_prev {
                continue;
            }
            st.stopped_seq = st.stopped_seq.saturating_add(1);
            let seq = st.stopped_seq;
            while st.stopped_log.len() >= MAX_STOPPED_AWAY_ENTRIES {
                st.stopped_log.pop_front();
            }
            st.stopped_log.push_back(StoppedRemoteResource {
                seq,
                kind: entry.kind,
                host_id: host_id.to_owned(),
                resource_id: entry.resource_id.clone(),
                stopped_at_ms: entry.stopped_at_ms,
                reason: entry.reason.clone(),
            });
            added += 1;
        }
        let next_seq = if new_epoch {
            max_seen
        } else {
            cur_seq.max(max_seen)
        };
        st.client_cursors
            .insert(host_id.to_owned(), (delta.epoch, next_seq));
        added
    }

    /// Build the returning-client delta of remote sessions and terminals stopped after `since_seq`.
    pub fn stopped_away_delta(
        &self,
        since_seq: u64,
        host_filter: Option<&str>,
    ) -> StoppedAwayDelta {
        self.stopped_away_delta_for_epoch(None, since_seq, host_filter)
    }

    /// Build the returning-client delta honoring `(since_epoch, since_seq)`: replays all retained
    /// entries from `0` with `truncated = true` whenever the producer's incarnation epoch changed
    /// (even if `latest_seq >= since_seq`) or `since_seq > latest_seq`.
    pub fn stopped_away_delta_for_epoch(
        &self,
        since_epoch: Option<u64>,
        since_seq: u64,
        host_filter: Option<&str>,
    ) -> StoppedAwayDelta {
        let st = self.lock();
        let latest_seq = st.stopped_seq;
        let epoch_mismatch = since_epoch.is_some_and(|e| e != st.stopped_epoch);
        let reset = epoch_mismatch || since_seq > latest_seq;
        let effective_since = if reset { 0 } else { since_seq };
        let truncated = reset
            || st
                .stopped_log
                .front()
                .is_some_and(|oldest| oldest.seq > effective_since.saturating_add(1));
        let stopped = st
            .stopped_log
            .iter()
            .filter(|entry| {
                entry.seq > effective_since && host_filter.is_none_or(|host| entry.host_id == host)
            })
            .cloned()
            .collect();
        StoppedAwayDelta {
            epoch: st.stopped_epoch,
            since_seq,
            latest_seq,
            truncated,
            stopped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::PeerAccess;
    use std::collections::BTreeSet;

    #[test]
    fn repair_migrates_blocked_proxies_without_unblocking_revoked_or_forgotten_hosts() {
        let access = PeerAccess::new("self-node");
        access.set_members(BTreeSet::from([
            "self-node".to_owned(),
            "host-a".to_owned(),
            "host-revoked".to_owned(),
            "host-forgotten".to_owned(),
        ]));
        access.revoke_member("host-revoked");

        let tracker = SessionProxyTracker::new();
        assert!(tracker.register_paired_host("host-a", 1));
        assert!(tracker.register_paired_host("host-revoked", 1));
        assert!(tracker.register_paired_host("host-forgotten", 1));

        tracker.register_proxy("px-a1", "host-a", 1);
        tracker.register_proxy("px-a2", "host-a", 1);
        tracker.register_proxy("px-rev", "host-revoked", 1);
        tracker.register_proxy("px-fgt", "host-forgotten", 1);

        // Re-pair starts: host-a proxies are blocked on stale generation; revoked/forgotten are blocked.
        assert_eq!(tracker.block_stale_proxies("host-a", 2), 2);
        assert_eq!(tracker.revoke_host("host-revoked", 1_000), 1);
        assert_eq!(tracker.forget_host("host-forgotten", 1_000), 1);

        assert!(!tracker.proxy("px-a1").unwrap().state.is_active());
        assert_eq!(
            tracker.proxy("px-rev").unwrap().state,
            ProxyBlockState::BlockedRevoked
        );
        assert_eq!(
            tracker.proxy("px-fgt").unwrap().state,
            ProxyBlockState::BlockedForgotten
        );

        // Re-pair host-a to generation 2: migrates px-a1 and px-a2, leaves revoked/forgotten blocked.
        let report = tracker
            .migrate_on_repair("host-a", 2, access.is_revoked("host-a"))
            .unwrap();
        assert_eq!(report.previous_generation, 1);
        assert_eq!(report.new_generation, 2);
        assert_eq!(report.migrated_proxy_ids, vec!["px-a1", "px-a2"]);
        assert!(report.still_blocked_proxy_ids.is_empty());

        for id in ["px-a1", "px-a2"] {
            let p = tracker.proxy(id).unwrap();
            assert_eq!(p.pairing_generation, 2);
            assert_eq!(p.state, ProxyBlockState::Active);
        }
        assert_eq!(
            tracker.proxy("px-rev").unwrap().state,
            ProxyBlockState::BlockedRevoked
        );
        assert_eq!(
            tracker.proxy("px-fgt").unwrap().state,
            ProxyBlockState::BlockedForgotten
        );

        // Attempting migration on revoked or forgotten hosts fails closed and keeps them blocked.
        assert_eq!(
            tracker.migrate_on_repair("host-revoked", 2, access.is_revoked("host-revoked")),
            Err(MigrationError::HostRevoked {
                host_id: "host-revoked".to_owned()
            })
        );
        assert_eq!(
            tracker.migrate_on_repair("host-forgotten", 2, access.is_revoked("host-forgotten")),
            Err(MigrationError::HostForgotten {
                host_id: "host-forgotten".to_owned()
            })
        );
        assert_eq!(
            tracker.migrate_on_repair("host-a", 2, false),
            Err(MigrationError::StaleGeneration {
                current: 2,
                requested: 2
            })
        );
    }

    #[test]
    fn returning_client_receives_stopped_sessions_and_terminals_delta_since_cursor() {
        let tracker = SessionProxyTracker::new();
        let s1 = tracker.record_stopped_remote(
            StoppedResourceKind::Session,
            "host-a",
            "sess-1",
            10_000,
            Some("host_restarted".to_owned()),
        );
        let client_cursor = s1;
        let s2 = tracker.record_stopped_remote(
            StoppedResourceKind::Terminal,
            "host-a",
            "term-9",
            11_000,
            Some("eof".to_owned()),
        );
        let s3 = tracker.record_stopped_remote(
            StoppedResourceKind::Session,
            "host-b",
            "sess-2",
            12_000,
            None,
        );
        assert_eq!((s1, s2, s3), (1, 2, 3));

        let delta = tracker.stopped_away_delta(client_cursor, None);
        assert_eq!(delta.since_seq, 1);
        assert_eq!(delta.latest_seq, 3);
        assert!(!delta.truncated);
        assert_eq!(delta.stopped.len(), 2);
        assert_eq!(delta.stopped[0].kind, StoppedResourceKind::Terminal);
        assert_eq!(delta.stopped[0].resource_id, "term-9");
        assert_eq!(delta.stopped[1].kind, StoppedResourceKind::Session);
        assert_eq!(delta.stopped[1].resource_id, "sess-2");

        let host_a_only = tracker.stopped_away_delta(client_cursor, Some("host-a"));
        assert_eq!(host_a_only.stopped.len(), 1);
        assert_eq!(host_a_only.stopped[0].resource_id, "term-9");

        // Producer restart into a higher epoch replays from 0 even when restarted latest_seq >= old cursor;
        // delayed older-epoch or same-epoch truncated responses never roll back or duplicate.
        let restarted = SessionProxyTracker::with_epoch(tracker.stopped_epoch() + 1);
        for id in ["s-post-1", "s-post-2", "s-post-3"] {
            restarted.record_stopped_remote(StoppedResourceKind::Session, "host-a", id, 20, None);
        }
        let reset_delta = restarted.stopped_away_delta_for_epoch(
            Some(tracker.stopped_epoch()),
            2,
            Some("host-a"),
        );
        assert!(reset_delta.truncated);
        assert_eq!(reset_delta.stopped.len(), 3);
        assert_eq!(
            tracker.ingest_remote_stopped_delta("host-a", &reset_delta),
            3
        );
        assert_eq!(tracker.client_stopped_cursor("host-a"), 3);
        assert_eq!(
            tracker.ingest_remote_stopped_delta("host-a", &host_a_only),
            0
        );
        let stale_same_epoch_trunc = StoppedAwayDelta {
            epoch: reset_delta.epoch,
            since_seq: 0,
            latest_seq: 1,
            truncated: true,
            stopped: vec![reset_delta.stopped[0].clone()],
        };
        assert_eq!(
            tracker.ingest_remote_stopped_delta("host-a", &stale_same_epoch_trunc),
            0
        );
        assert_eq!(tracker.client_stopped_cursor("host-a"), 3);
    }
}
