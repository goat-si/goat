//! Host usage, peer access and memory sync.

use super::memory_backoff::{Now, Turn};
use super::*;

/// The refusal of a peer whose Memory Sync is off. The app matches this text.
const REMOTE_SYNC_DISABLED: &str = "Remote machine has Memory Sync disabled";

/// How long a peer's usage ledger read over /mesh/usage is reused for a read without refresh. The
/// peer serves its own cached ledger anyway; this keeps a busy Usage page (several windows, tab
/// switches, the whole fleet) from dialing every peer on every read.
pub const PEER_USAGE_CACHE_TTL: Duration = Duration::from_secs(30);
/// Most peers one fleet usage read asks; the rest are counted as omitted.
pub const FLEET_USAGE_MAX_REMOTES: usize = 32;
/// Most peers asked at once during a fleet usage read.
pub const FLEET_USAGE_CONCURRENCY: usize = 8;
/// How long one peer's /mesh/usage read may take: the relay dial and hello (2-3 s over the Pen 2
/// relay) plus the peer's own wait for a cold first scan
/// ([goat2_host_peer::peer::PEER_USAGE_REFRESH_TIMEOUT], 10 s).
pub const PEER_USAGE_READ_TIMEOUT: Duration = Duration::from_secs(15);
/// The whole fleet usage read ends after this; peers that did not answer read as unreachable. It
/// leaves room for one full [PEER_USAGE_READ_TIMEOUT] after a short wait for a concurrency slot.
pub const FLEET_USAGE_BUDGET: Duration = Duration::from_secs(20);

// The reader outwaits the peer's own scan wait plus a relay dial, and the fleet outwaits one reader.
const _: () = assert!(
    PEER_USAGE_READ_TIMEOUT.as_secs()
        >= goat2_host_peer::peer::PEER_USAGE_REFRESH_TIMEOUT.as_secs() + 3
        && FLEET_USAGE_BUDGET.as_secs() > PEER_USAGE_READ_TIMEOUT.as_secs()
);

/// One peer's answer in a [PenLinks::fetch_fleet_usage] read: its device id, the name the mesh
/// knows it by, and its ledger or why there is none.
pub type FleetUsageAnswer = (String, String, Result<PeerHostUsage, PeerStatusError>);

/// The answers of a fleet usage read and how many enabled peers were left out by the bound.
#[derive(Debug)]
pub struct FleetUsageFanout {
    pub answers: Vec<FleetUsageAnswer>,
    pub omitted: usize,
}

/// A peer's ledger in [PenLinks]'s usage cache, with the member incarnation it was read from.
#[derive(Debug, Clone)]
pub(super) struct CachedPeerUsage {
    pub(super) at: std::time::Instant,
    pub(super) pen_node_id: String,
    pub(super) member_gen: u64,
    pub(super) usage: PeerHostUsage,
}

impl PenLinks {
    /// The member incarnation a usage read of `(pen_node_id, device_id)` may use now: the member's generation when
    /// it is still bound to that device, enabled, connected to this session and free of identity alerts.
    fn usage_read_incarnation(&self, pen_node_id: &str, device_id: &str) -> Option<u64> {
        let member_gen = self
            .members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)?
            .member_gen;
        self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen)
            .then_some(member_gen)
    }

    /// Tests: put `usage` in the peer usage cache as if `device_id` had just answered over its current incarnation.
    #[cfg(test)]
    pub(crate) fn seed_usage_cache_for_test(
        &self,
        pen_node_id: &str,
        device_id: &str,
        usage: PeerHostUsage,
    ) {
        let member_gen = self
            .usage_read_incarnation(pen_node_id, device_id)
            .expect("an authorized member");
        self.usage_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                device_id.to_owned(),
                CachedPeerUsage {
                    at: std::time::Instant::now(),
                    pen_node_id: pen_node_id.to_owned(),
                    member_gen,
                    usage,
                },
            );
    }

    /// [Self::fetch_host_usage_for_member_with_refresh] through a per-peer cache: a read without
    /// `refresh` reuses a ledger this host read from the same peer within [PEER_USAGE_CACHE_TTL], and only while
    /// that peer is still the same authorized incarnation (bound to the device, enabled, no identity alert, the
    /// member generation the ledger was read from). Anything else drops the entry and reads as an uncached call
    /// does, so a disabled, flagged or rejoined machine is refused exactly as without the cache. Only answers are
    /// cached, so a peer that failed is asked again next time.
    pub async fn fetch_host_usage_cached(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        refresh: bool,
    ) -> Result<PeerHostUsage, PeerStatusError> {
        let incarnation = self.usage_read_incarnation(pen_node_id, device_id);
        {
            let mut cache = self.usage_cache.lock().unwrap_or_else(|p| p.into_inner());
            cache.retain(|_, entry| entry.at.elapsed() < PEER_USAGE_CACHE_TTL);
            let current = cache.get(device_id).filter(|entry| {
                incarnation == Some(entry.member_gen) && entry.pen_node_id == pen_node_id
            });
            match current {
                Some(entry) if !refresh => return Ok(entry.usage.clone()),
                Some(_) => {}
                None => {
                    cache.remove(device_id);
                }
            }
        }
        let usage = self
            .fetch_host_usage_for_member_with_refresh(pen_node_id, device_id, refresh)
            .await?;
        // Cache only what the still-current incarnation answered: a machine disabled or flagged while the read was
        // in flight leaves nothing behind.
        if let Some(member_gen) = incarnation.filter(|read_gen| {
            self.usage_read_incarnation(pen_node_id, device_id) == Some(*read_gen)
        }) {
            self.usage_cache
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(
                    device_id.to_owned(),
                    CachedPeerUsage {
                        at: std::time::Instant::now(),
                        pen_node_id: pen_node_id.to_owned(),
                        member_gen,
                        usage: usage.clone(),
                    },
                );
        }
        Ok(usage)
    }

    /// Reads the usage ledger of every bound, enabled peer except `local_device_id`: at most
    /// [FLEET_USAGE_MAX_REMOTES] peers in the order `order` leaves them, [FLEET_USAGE_CONCURRENCY]
    /// at a time, all within [FLEET_USAGE_BUDGET], through [Self::fetch_host_usage_cached].
    pub async fn fetch_fleet_usage(
        self: &Arc<Self>,
        local_device_id: &str,
        refresh: bool,
        order: impl FnOnce(&mut Vec<(String, String, String)>),
    ) -> FleetUsageFanout {
        let mut members: Vec<(String, String, String)> = self
            .bound_members()
            .into_iter()
            .filter(|(_, device_id, _)| device_id != local_device_id)
            .collect();
        order(&mut members);
        let omitted = members.len().saturating_sub(FLEET_USAGE_MAX_REMOTES);
        members.truncate(FLEET_USAGE_MAX_REMOTES);
        let sem = Arc::new(tokio::sync::Semaphore::new(FLEET_USAGE_CONCURRENCY));
        let deadline = tokio::time::Instant::now() + FLEET_USAGE_BUDGET;
        let over_budget = || {
            Err(PeerStatusError::Unreachable(
                "fleet usage read ran out of time".into(),
            ))
        };
        let reads = members.into_iter().map(|(pen_node_id, device_id, name)| {
            let links = self.clone();
            let sem = sem.clone();
            async move {
                let result = match tokio::time::timeout_at(deadline, sem.acquire_owned()).await {
                    Ok(Ok(_permit)) => tokio::time::timeout_at(
                        deadline,
                        links.fetch_host_usage_cached(&pen_node_id, &device_id, refresh),
                    )
                    .await
                    .unwrap_or_else(|_| over_budget()),
                    _ => over_budget(),
                };
                (device_id, name, result)
            }
        });
        FleetUsageFanout {
            answers: futures_util::future::join_all(reads).await,
            omitted,
        }
    }

    /// Fetch live [PeerHostUsage] over Pen 2 for a specific authorized `(pen_node_id, device_id)`.
    pub async fn fetch_host_usage_for_member(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
    ) -> Result<PeerHostUsage, PeerStatusError> {
        self.fetch_host_usage_for_member_with_refresh(pen_node_id, device_id, false)
            .await
    }

    /// Fetch live [PeerHostUsage] over Pen 2 for a specific authorized `(pen_node_id, device_id)`,
    /// propagating `refresh: true` via `/mesh/usage?refresh=true` when requested.
    pub async fn fetch_host_usage_for_member_with_refresh(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        refresh: bool,
    ) -> Result<PeerHostUsage, PeerStatusError> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err(PeerStatusError::NotFound);
        }
        let (target, member_gen, offline) = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get(pen_node_id) else {
                return Err(PeerStatusError::NotFound);
            };
            (
                ServiceTarget {
                    node_id: m.info.node_id.clone(),
                    noise_pub: m.info.noise_pub.clone(),
                },
                m.member_gen,
                !m.info.online && !m.connected,
            )
        };
        if self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
            || self.machine_enabled(device_id) != Some(true)
            || self.alerts.claimed(pen_node_id).is_some()
        {
            return Err(PeerStatusError::NotFound);
        }
        // Pen reports the machine offline and no link to it is up: a dial could only wait out the
        // read timeout, holding a fleet slot meanwhile.
        if offline {
            return Err(PeerStatusError::Unreachable(
                "the remote could not be reached: the machine is offline".into(),
            ));
        }
        let deadline = tokio::time::Instant::now() + PEER_USAGE_READ_TIMEOUT;
        let run = async {
            let _slot = self
                .links
                .gate()
                .admit(self.dial_rank_for_node(pen_node_id))
                .await;
            if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
                return Err(PeerStatusError::NotFound);
            }
            let mut socket = dial_path(&self.transport, &target, peer_usage_path(refresh))
                .await
                .map_err(|e| PeerStatusError::Unreachable(e.to_string()))?;
            let check = HelloCheck {
                expect_device: Some(device_id.to_owned()),
            };
            let hello = match read_hello(&mut socket, &check).await {
                Ok(hello) => hello,
                Err(HelloError::Identity) => {
                    self.on_rpc_identity_refused(
                        pen_node_id,
                        device_id,
                        member_gen,
                        "usage peer hello refused: device id mismatch",
                    );
                    return Err(PeerStatusError::IdentityMismatch);
                }
                Err(HelloError::Version) => {
                    self.on_rpc_version_mismatch(pen_node_id, device_id, member_gen);
                    return Err(PeerStatusError::VersionMismatch);
                }
                Err(e) => return Err(PeerStatusError::Unreachable(e.to_string())),
            };
            if !hello.hello.capabilities.iter().any(|c| c == "usage") {
                return Err(PeerStatusError::Unsupported(
                    "remote host does not advertise usage capability".into(),
                ));
            }
            let payload_text = loop {
                match socket.next().await {
                    Some(Ok(Message::Text(text))) => break text,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Ok(Message::Close(_))) | None => {
                        return Err(PeerStatusError::Unreachable(
                            "remote host closed before returning usage snapshot".into(),
                        ));
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => {
                        return Err(PeerStatusError::Unreachable(e.to_string()));
                    }
                }
            };
            let usage: PeerHostUsage = serde_json::from_str(&payload_text).map_err(|_| {
                PeerStatusError::Unsupported(
                    "remote host returned an unreadable usage payload".into(),
                )
            })?;
            if usage.machine.node_id != device_id {
                self.on_rpc_identity_refused(
                    pen_node_id,
                    device_id,
                    member_gen,
                    "usage payload machine id did not match bound device id",
                );
                return Err(PeerStatusError::IdentityMismatch);
            }
            if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
                return Err(PeerStatusError::NotFound);
            }
            Ok(usage)
        };
        tokio::time::timeout_at(
            deadline,
            self.guard_peer_rpc(pen_node_id, device_id, member_gen, run),
        )
        .await
        .unwrap_or_else(|_| {
            Err(PeerStatusError::Unreachable(
                "remote host usage request timed out".into(),
            ))
        })
    }

    /// Attaches the live [`crate::ws::peer::PeerAccess`] table so outbound `/mesh/memory`
    /// sync enforces [`crate::ws::peer::PeerCapability::MemorySync`] fail-closed before dialing.
    pub fn set_peer_access(&self, access: Arc<crate::ws::peer::PeerAccess>) {
        *self.peer_access.lock().unwrap_or_else(|p| p.into_inner()) = Some(access);
    }

    /// Runs one bidirectional Pen 2 `/mesh/memory` sync round with a specific bound peer.
    ///
    /// Enforces `PeerCapability::MemorySync` fail-closed, short-circuits offline peers (recording
    /// `MemorySyncPeerState::Idle` with `"peer is offline"`), bounds dial + round duration, and
    /// records + logs failures instead of silently dropping them.
    pub async fn sync_memory_peer(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        peer_name: &str,
        memory: &crate::memory::MemoryService,
    ) -> crate::memory::links::PeerSyncOutcome {
        const MEMORY_SYNC_PEER_TIMEOUT: Duration = Duration::from_secs(30);

        if !memory.is_sync_enabled() {
            return crate::memory::links::PeerSyncOutcome::Failed(
                "memory sync is disabled".to_owned(),
            );
        }
        let Some(access) = self
            .peer_access
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .or_else(|| memory.peer_access())
        else {
            tracing::warn!(
                target: "goat2_host_mesh::pen_links",
                node = %pen_node_id,
                device = %device_id,
                "outbound memory sync refused: peer access policy unavailable"
            );
            return crate::memory::links::PeerSyncOutcome::Failed(
                "outbound memory sync refused: peer access policy unavailable".to_owned(),
            );
        };
        if !crate::memory::links::is_trusted_outbound_memory_peer(
            Some(&access),
            pen_node_id,
            device_id,
        ) {
            tracing::debug!(
                target: "goat2_host_mesh::pen_links",
                node = %pen_node_id,
                device = %device_id,
                "skipping outbound memory sync: peer is not a trusted memory sync member"
            );
            return crate::memory::links::PeerSyncOutcome::Failed(
                "outbound memory sync refused: peer is not a trusted memory sync member".to_owned(),
            );
        }
        let mut state_rx = self.state_tx.subscribe();
        let (target, member_gen, conn_gen, offline) = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get(pen_node_id) else {
                return crate::memory::links::PeerSyncOutcome::Failed(
                    "peer is not in the mesh".to_owned(),
                );
            };
            (
                ServiceTarget {
                    node_id: m.info.node_id.clone(),
                    noise_pub: m.info.noise_pub.clone(),
                },
                m.member_gen,
                m.conn_gen,
                !m.info.online && !m.connected,
            )
        };
        let incarnation = super::memory_backoff::Incarnation {
            member_gen,
            conn_gen,
        };
        let backoff = || {
            self.memory_backoff
                .lock()
                .unwrap_or_else(|p| p.into_inner())
        };
        let refused = || {
            crate::memory::links::PeerSyncOutcome::Failed(
                "peer is no longer enabled or bound".to_owned(),
            )
        };
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return refused();
        }
        if offline {
            backoff().seen_offline(pen_node_id);
            let _ = memory
                .set_peer_state(
                    device_id.to_owned(),
                    Some(pen_node_id.to_owned()),
                    Some(peer_name.to_owned()),
                    goat2_contracts::MemorySyncPeerState::Idle,
                    Some("peer is offline".to_owned()),
                )
                .await;
            tracing::debug!(
                target: "goat2_host_mesh::pen_links",
                node = %pen_node_id,
                device = %device_id,
                "skipping outbound memory sync dial: peer is offline"
            );
            return crate::memory::links::PeerSyncOutcome::Failed("peer is offline".to_owned());
        }
        let show_row = |(state, reason): super::memory_backoff::Shown| {
            memory.set_peer_state(
                device_id.to_owned(),
                Some(pen_node_id.to_owned()),
                Some(peer_name.to_owned()),
                state,
                Some(reason),
            )
        };
        let turn = backoff().turn(pen_node_id, incarnation, Now::read());
        if let Turn::Wait(left, row) = turn {
            if let Some(row) = row {
                let _ = show_row(row).await;
            }
            tracing::debug!(
                target: "goat2_host_mesh::pen_links",
                node = %pen_node_id,
                device = %device_id,
                wait_s = left.as_secs(),
                "skipping outbound memory sync dial: waiting after failed or refused rounds"
            );
            return crate::memory::links::PeerSyncOutcome::Failed(format!(
                "memory sync paused after failed rounds; retrying in {} s",
                left.as_secs().max(1)
            ));
        }
        let run = async {
            let _slot = self
                .links
                .gate()
                .admit(self.dial_rank_for_node(pen_node_id))
                .await;
            if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
                return refused();
            }
            let socket = match super::card_source::dial_memory_path(
                &self.transport,
                &target,
                PEER_MEMORY_PATH,
            )
            .await
            {
                Ok(s) => {
                    // Only a machine whose sync is on accepts, so what happens to this round is an ordinary failure.
                    backoff().end_park(pen_node_id, "it accepted a session");
                    s
                }
                Err(super::card_source::MemorySyncDialError::RemoteDisabled) => {
                    let msg = REMOTE_SYNC_DISABLED.to_owned();
                    let _ = memory
                        .set_peer_state(
                            device_id.to_owned(),
                            Some(pen_node_id.to_owned()),
                            Some(peer_name.to_owned()),
                            goat2_contracts::MemorySyncPeerState::Disabled,
                            Some(msg.clone()),
                        )
                        .await;
                    return crate::memory::links::PeerSyncOutcome::Refused(msg);
                }
                Err(super::card_source::MemorySyncDialError::Forbidden) => {
                    let msg = "Remote machine refused Memory Sync (HTTP 403 — check Memory Sync setting or device authorization)".to_owned();
                    let _ = memory
                        .set_peer_state(
                            device_id.to_owned(),
                            Some(pen_node_id.to_owned()),
                            Some(peer_name.to_owned()),
                            goat2_contracts::MemorySyncPeerState::Error,
                            Some(msg.clone()),
                        )
                        .await;
                    return crate::memory::links::PeerSyncOutcome::Refused(msg);
                }
                Err(super::card_source::MemorySyncDialError::Transport(err)) => {
                    let msg = format!("memory sync dial failed: {err}");
                    let _ = memory
                        .set_peer_state(
                            device_id.to_owned(),
                            Some(pen_node_id.to_owned()),
                            Some(peer_name.to_owned()),
                            goat2_contracts::MemorySyncPeerState::Error,
                            Some(msg.clone()),
                        )
                        .await;
                    return crate::memory::links::PeerSyncOutcome::Failed(msg);
                }
            };
            crate::memory::links::run_client_sync_round_trusted(
                socket,
                memory,
                &access,
                pen_node_id,
                device_id,
                peer_name,
            )
            .await
        };
        tokio::pin!(run);
        let deadline = tokio::time::sleep(MEMORY_SYNC_PEER_TIMEOUT);
        tokio::pin!(deadline);
        let outcome = loop {
            tokio::select! {
                result = &mut run => {
                    break if self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
                        result
                    } else {
                        refused()
                    };
                }
                _ = &mut deadline => {
                    let msg = "memory sync peer round timed out".to_owned();
                    let _ = memory
                        .set_peer_state(
                            device_id.to_owned(),
                            Some(pen_node_id.to_owned()),
                            Some(peer_name.to_owned()),
                            goat2_contracts::MemorySyncPeerState::Error,
                            Some(msg.clone()),
                        )
                        .await;
                    break crate::memory::links::PeerSyncOutcome::Failed(msg);
                }
                changed = state_rx.changed() => {
                    if changed.is_err() || !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
                        let msg = "memory sync aborted: peer state or authorization changed".to_owned();
                        let _ = memory
                            .set_peer_state(
                                device_id.to_owned(),
                                Some(pen_node_id.to_owned()),
                                Some(peer_name.to_owned()),
                                goat2_contracts::MemorySyncPeerState::Idle,
                                Some(msg),
                            )
                            .await;
                        break refused();
                    }
                }
            }
        };
        let now = Now::read();
        const UNSUPPORTED: &str = "remote host does not advertise memory_sync/1";
        let error = match &outcome {
            crate::memory::links::PeerSyncOutcome::Failed(error) => error,
            _ => UNSUPPORTED,
        };
        // The 1st, 2nd, 4th, 8th, ... failure in a row is a warning; the rest are debug lines.
        let failures = match &outcome {
            crate::memory::links::PeerSyncOutcome::Synced => {
                backoff().end(pen_node_id, "it synced");
                0
            }
            crate::memory::links::PeerSyncOutcome::Refused(reason) => {
                let state = if reason == REMOTE_SYNC_DISABLED {
                    goat2_contracts::MemorySyncPeerState::Disabled
                } else {
                    goat2_contracts::MemorySyncPeerState::Error
                };
                if backoff().refused(pen_node_id, incarnation, now, state, reason) {
                    tracing::warn!(target: "goat2_host_mesh::pen_links", node = %pen_node_id, device = %device_id, %reason, "memory sync parked: tried once an hour until this machine syncs with us or a person asks");
                }
                0
            }
            _ => {
                let (failures, still_parked) =
                    backoff().failed(pen_node_id, incarnation, now, error);
                if let Some(row) = still_parked {
                    let _ = show_row(row).await;
                }
                failures
            }
        };
        let warn = failures.is_power_of_two();
        match &outcome {
            crate::memory::links::PeerSyncOutcome::Synced
            | crate::memory::links::PeerSyncOutcome::Refused(_) => {}
            crate::memory::links::PeerSyncOutcome::Unsupported => {
                let msg = UNSUPPORTED.to_owned();
                let _ = memory
                    .set_peer_state(
                        device_id.to_owned(),
                        Some(pen_node_id.to_owned()),
                        Some(peer_name.to_owned()),
                        goat2_contracts::MemorySyncPeerState::Error,
                        Some(msg.clone()),
                    )
                    .await;
                if warn {
                    tracing::warn!(target: "goat2_host_mesh::pen_links", node = %pen_node_id, device = %device_id, failures, "{msg}");
                } else {
                    tracing::debug!(target: "goat2_host_mesh::pen_links", node = %pen_node_id, device = %device_id, failures, "{msg}");
                }
            }
            crate::memory::links::PeerSyncOutcome::Failed(err) => {
                if warn {
                    tracing::warn!(target: "goat2_host_mesh::pen_links", node = %pen_node_id, device = %device_id, error = %err, failures, "outbound memory sync failed");
                } else {
                    tracing::debug!(target: "goat2_host_mesh::pen_links", node = %pen_node_id, device = %device_id, error = %err, failures, "outbound memory sync failed");
                }
            }
        }
        outcome
    }

    /// Syncs memory with every bound mesh member `round` covers, prioritizing the remote Pen Hub first
    /// and running with bounded concurrency so an offline peer never stalls syncing with reachable peers.
    pub async fn sync_memory_all(
        self: &Arc<Self>,
        memory: &crate::memory::MemoryService,
        round: &crate::memory::sync::SyncRound,
    ) -> Vec<(String, crate::memory::links::PeerSyncOutcome)> {
        const MEMORY_SYNC_CONCURRENCY: usize = 4;

        if !memory.is_sync_enabled() {
            return Vec::new();
        }
        let backoff = || {
            self.memory_backoff
                .lock()
                .unwrap_or_else(|p| p.into_inner())
        };
        for pen_node_id in round.opened_to_us() {
            backoff().end(pen_node_id, "it opened a session to us");
        }
        let mut peers: Vec<(String, String, String)> = self
            .bound_members()
            .into_iter()
            .filter(|(_, device_id, _)| round.covers(device_id))
            .collect();
        if peers.is_empty() {
            return Vec::new();
        }
        for (pen_node_id, device_id, _) in &peers {
            if round.person_asked_for(device_id) {
                backoff().end(pen_node_id, "a person asked");
            }
        }
        if let Some(hub_dev) = self.remote_pen_hub_device_id() {
            peers.sort_by_key(|(_, device_id, _)| device_id != &hub_dev);
        }
        let sem = Arc::new(tokio::sync::Semaphore::new(MEMORY_SYNC_CONCURRENCY));
        let tasks = peers.into_iter().map(|(pen_node_id, device_id, name)| {
            let links = Arc::clone(self);
            let sem = Arc::clone(&sem);
            async move {
                let _permit = sem.acquire_owned().await;
                let outcome = links
                    .sync_memory_peer(&pen_node_id, &device_id, &name, memory)
                    .await;
                (device_id, outcome)
            }
        });
        futures_util::future::join_all(tasks).await
    }
}
