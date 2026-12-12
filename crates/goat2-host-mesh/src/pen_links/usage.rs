//! Host usage, peer access and memory sync.

use super::*;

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
    pub async fn sync_memory_peer(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        peer_name: &str,
        memory: &crate::memory::MemoryService,
    ) -> crate::memory::links::PeerSyncOutcome {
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
            return crate::memory::links::PeerSyncOutcome::Failed(
                "outbound memory sync refused: peer access policy unavailable".to_owned(),
            );
        };
        if !crate::memory::links::is_trusted_outbound_memory_peer(
            Some(&access),
            pen_node_id,
            device_id,
        ) {
            return crate::memory::links::PeerSyncOutcome::Failed(
                "outbound memory sync refused: peer is not a trusted memory sync member".to_owned(),
            );
        }
        let mut state_rx = self.state_tx.subscribe();
        let (target, member_gen) = {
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
            )
        };
        let refused = || {
            crate::memory::links::PeerSyncOutcome::Failed(
                "peer is no longer enabled or bound".to_owned(),
            )
        };
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return refused();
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
            let socket = match dial_path(&self.transport, &target, PEER_MEMORY_PATH).await {
                Ok(s) => s,
                Err(err) => return crate::memory::links::PeerSyncOutcome::Failed(err.to_string()),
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
        loop {
            tokio::select! {
                result = &mut run => return if self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) { result } else { refused() },
                changed = state_rx.changed() => {
                    if changed.is_err() || !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) { return refused(); }
                }
            }
        }
    }

    /// Syncs memory with every bound mesh member (or one specific `target_device_id`).
    pub async fn sync_memory_all(
        self: &Arc<Self>,
        memory: &crate::memory::MemoryService,
        target_device_id: Option<&str>,
    ) {
        if !memory.is_sync_enabled() {
            return;
        }
        let peers = self.bound_members();
        for (pen_node_id, device_id, name) in peers {
            if let Some(target) = target_device_id
                && target != device_id
            {
                continue;
            }
            let _ = self
                .sync_memory_peer(&pen_node_id, &device_id, &name, memory)
                .await;
        }
    }
}
