//! Mux connections and the legacy host-status fetch, built on shared peer RPC handshake/fencing.

use super::peer_rpc::{OneShotRpcSpec, PeerCloseError};
use super::*;

enum MuxPoolLookup {
    Reuse(Arc<MuxPeerConn>),
    NeedDial(Option<Arc<MuxPeerConn>>),
}

impl PenLinks {
    fn mux_member_authorized_locked(
        &self,
        pool: &MuxPoolState,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) -> bool {
        !pool.stopped
            && !self.session_proxies.is_host_blocked(device_id)
            && self
                .session_proxies
                .proxy(&format!("device:{device_id}"))
                .is_none_or(|p| p.state.is_active())
            && pool.active_members.get(pen_node_id).copied() == Some(member_gen)
            && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
            && self.machine_enabled(device_id) == Some(true)
            && self.alerts.claimed(pen_node_id).is_none()
    }

    fn lookup_mux_conn_locked(
        &self,
        pool: &mut MuxPoolState,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) -> Result<MuxPoolLookup, MuxFetchOutcome> {
        if !self.mux_member_authorized_locked(pool, pen_node_id, device_id, member_gen) {
            return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
        }
        if pool.legacy_no_mux.contains(pen_node_id) {
            return Err(MuxFetchOutcome::FallbackLegacy);
        }
        if let Some(existing) = pool.conns.get(pen_node_id) {
            if !existing.is_closed()
                && existing.hello.machine.node_id == device_id
                && existing.member_gen == member_gen
            {
                return Ok(MuxPoolLookup::Reuse(existing.clone()));
            }
            return Ok(MuxPoolLookup::NeedDial(pool.conns.remove(pen_node_id)));
        }
        Ok(MuxPoolLookup::NeedDial(None))
    }

    /// Takes the machine's pooled mux stream out of the pool (PERF-P1-08: its card link just moved onto a direct
    /// path), so the next request dials a fresh stream, which Pen races with the direct head start. Requests already
    /// in flight hold the stream themselves and finish on it; it closes when the last one lets go. The peer generation
    /// moves on, so a dial that started before this does not put an older stream back.
    pub(super) fn retire_mux_conn(&self, pen_node_id: &str) {
        let retired = {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            let generation = pool.peer_gen.entry(pen_node_id.to_owned()).or_insert(0);
            *generation = generation.wrapping_add(1);
            pool.conns.remove(pen_node_id)
        };
        drop(retired);
    }

    #[cfg(test)]
    pub(super) async fn get_or_dial_mux_conn(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        target: &ServiceTarget,
    ) -> Result<(Arc<MuxPeerConn>, bool), MuxFetchOutcome> {
        self.get_or_dial_mux_conn_tracked(pen_node_id, device_id, member_gen, target, None)
            .await
    }

    pub(super) async fn get_or_dial_mux_conn_tracked(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        target: &ServiceTarget,
        tracker: Option<&RemoteAttemptTracker>,
    ) -> Result<(Arc<MuxPeerConn>, bool), MuxFetchOutcome> {
        // Fast path: reuse an already open, healthy persistent mux stream without taking the dial lock.
        let dial_lock = {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            let drop_stale =
                match self.lookup_mux_conn_locked(&mut pool, pen_node_id, device_id, member_gen)? {
                    MuxPoolLookup::Reuse(conn) => {
                        drop(pool);
                        self.mux_reuses.fetch_add(1, Ordering::Relaxed);
                        return Ok((conn, true));
                    }
                    MuxPoolLookup::NeedDial(stale) => stale,
                };
            let lock = pool
                .dial_locks
                .entry(pen_node_id.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone();
            drop(pool);
            drop(drop_stale);
            lock
        };

        // Single-flight dial per peer so concurrent callers share ONE persistent stream.
        let _dial_guard = dial_lock.lock().await;

        // Re-check pool in case an earlier concurrent dialer already established the stream,
        // marked the peer legacy, or membership/generation/session ended.
        let gen_before = {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            let drop_stale =
                match self.lookup_mux_conn_locked(&mut pool, pen_node_id, device_id, member_gen)? {
                    MuxPoolLookup::Reuse(conn) => {
                        drop(pool);
                        self.mux_reuses.fetch_add(1, Ordering::Relaxed);
                        return Ok((conn, true));
                    }
                    MuxPoolLookup::NeedDial(stale) => stale,
                };
            let gen_now = pool.peer_gen.get(pen_node_id).copied().unwrap_or(0);
            drop(pool);
            drop(drop_stale);
            gen_now
        };

        let _slot = self
            .admit_rpc_slot(pen_node_id, device_id, member_gen, tracker)
            .await
            .map_err(MuxFetchOutcome::Error)?;
        let mut socket = match dial_path(&self.transport, target, PEER_MUX_PATH).await {
            Ok(s) => s,
            Err(LinkError::Refused) => {
                let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
                if pool.stopped
                    || pool.active_members.get(pen_node_id).copied() != Some(member_gen)
                    || pool.peer_gen.get(pen_node_id).copied().unwrap_or(0) != gen_before
                {
                    return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
                }
                pool.legacy_no_mux.insert(pen_node_id.to_owned());
                return Err(MuxFetchOutcome::FallbackLegacy);
            }
            Err(e) => {
                return Err(MuxFetchOutcome::Error(PeerStatusError::Unreachable(
                    e.to_string(),
                )));
            }
        };
        let hello = self
            .read_rpc_hello(&mut socket, pen_node_id, device_id, member_gen, "mux")
            .await
            .map_err(MuxFetchOutcome::Error)?;

        let seq = self.next_activity_seq();
        let conn = MuxPeerConn::from_socket(socket, hello, member_gen, seq);
        let focus_nodes = self.focus_pen_nodes();
        let mut evicted_conns: Vec<Arc<MuxPeerConn>> = Vec::new();
        {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            if !self.mux_member_authorized_locked(&pool, pen_node_id, device_id, member_gen)
                || pool.peer_gen.get(pen_node_id).copied().unwrap_or(0) != gen_before
            {
                drop(pool);
                drop(conn);
                return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
            }
            let pairing_gen = self.session_proxies.current_pairing_generation(device_id);
            let proxy = self.register_active_session_proxy(
                format!("device:{device_id}"),
                device_id,
                pairing_gen,
            );
            if !proxy.state.is_active() {
                drop(pool);
                drop(conn);
                return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
            }
            pool.legacy_no_mux.remove(pen_node_id);
            let closed_nodes: Vec<String> = pool
                .conns
                .iter()
                .filter(|(_, c)| c.is_closed())
                .map(|(k, _)| k.clone())
                .collect();
            for node in closed_nodes {
                if let Some(removed) = pool.conns.remove(&node) {
                    evicted_conns.push(removed);
                }
            }
            // As many pooled streams as card links can be open (launched-child links included).
            let cap = self.config.total_links();
            if cap > 0 {
                while pool.conns.len() >= cap && !pool.conns.contains_key(pen_node_id) {
                    let victim = pool
                        .conns
                        .iter()
                        .min_by(|(a_node, a_conn), (b_node, b_conn)| {
                            let a_focus = focus_nodes.contains(*a_node);
                            let b_focus = focus_nodes.contains(*b_node);
                            a_focus
                                .cmp(&b_focus)
                                .then_with(|| a_conn.last_used().cmp(&b_conn.last_used()))
                                .then_with(|| a_node.cmp(b_node))
                        })
                        .map(|(k, _)| k.clone());
                    let Some(victim_node) = victim else {
                        break;
                    };
                    if let Some(removed) = pool.conns.remove(&victim_node) {
                        evicted_conns.push(removed);
                    }
                }
                if let Some(prev) = pool.conns.insert(pen_node_id.to_owned(), conn.clone()) {
                    evicted_conns.push(prev);
                }
            }
        }
        // A pooled stream is something for the idle reaper to age out: arm its timer (Perf-R7).
        self.work_wake.notify_one();
        let evicted_count = evicted_conns.iter().filter(|c| !c.is_closed()).count();
        drop(evicted_conns);
        if evicted_count > 0 {
            self.lru_evictions
                .fetch_add(evicted_count as u64, Ordering::Relaxed);
        }
        self.mux_dials.fetch_add(1, Ordering::Relaxed);
        Ok((conn, false))
    }

    #[allow(clippy::too_many_arguments)] // reason: each argument is part of one host-status request (moved unchanged)
    pub(super) async fn fetch_host_status_via_mux(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        obs_seq: &AtomicU64,
        tracker: &RemoteAttemptTracker,
        target: &ServiceTarget,
        count_as_activity: bool,
    ) -> Result<PeerHostStatus, MuxFetchOutcome> {
        // The hash of the status held, sent so an unchanged status comes back small; dropped for
        // a retry when the held copy changed before the answer arrived.
        let mut held_hash = self
            .members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .and_then(|m| m.last_status_hash.clone());
        for attempt in 0..2 {
            if attempt > 0 {
                tracker.reset();
                obs_seq.store(self.next_gen(), Ordering::SeqCst);
            }
            let current_obs_seq = obs_seq.load(Ordering::SeqCst);
            let (conn, reused) = self
                .get_or_dial_mux_conn_tracked(
                    pen_node_id,
                    device_id,
                    member_gen,
                    target,
                    Some(tracker),
                )
                .await?;
            let seq = if count_as_activity {
                self.touch_member_activity(pen_node_id)
            } else {
                self.next_activity_seq()
            };
            if reused {
                tracker.mark_started();
            }
            // the round trip on an open stream keeps its own budget, whatever the dial took
            let (stopped_away_epoch, stopped_away_since) =
                self.stopped_away_cursor_with_epoch(device_id);
            let reply = tokio::time::timeout(
                HOST_STATUS_RPC_TIMEOUT,
                conn.request_with(
                    PeerMuxRequest {
                        if_status_hash: held_hash.clone(),
                        stopped_away_epoch,
                        stopped_away_since: Some(stopped_away_since),
                        ..PeerMuxRequest::new(String::new(), PeerMuxOp::HostStatus)
                    },
                    seq,
                ),
            )
            .await
            .unwrap_or_else(|_| {
                Err(PeerStatusError::Unreachable(
                    "remote host status request timed out".into(),
                ))
            });
            match reply {
                Ok(MuxReply {
                    resp,
                    bytes_in,
                    bytes_out,
                }) => {
                    if !resp.ok {
                        return Err(MuxFetchOutcome::Error(PeerStatusError::Unsupported(
                            resp.error
                                .unwrap_or_else(|| "remote host returned mux error".into()),
                        )));
                    }
                    let Some(status) = resp.status else {
                        return Err(MuxFetchOutcome::Error(PeerStatusError::Unsupported(
                            "remote host returned an empty mux status payload".into(),
                        )));
                    };
                    let status = if resp.status_unchanged {
                        // Only the hash this hub sent, echoed back, vouches for the held part.
                        let completed = (resp.status_hash.is_some()
                            && resp.status_hash == held_hash)
                            .then(|| {
                                self.complete_unchanged_status(
                                    pen_node_id,
                                    held_hash.as_deref(),
                                    status,
                                )
                            })
                            .flatten();
                        match completed {
                            Some(full) => full,
                            None if attempt == 0 => {
                                held_hash = None;
                                continue;
                            }
                            None => {
                                return Err(MuxFetchOutcome::Error(PeerStatusError::Unsupported(
                                    "remote host answered an unchanged status it could not vouch for"
                                        .into(),
                                )));
                            }
                        }
                    } else {
                        status
                    };
                    self.verify_rpc_payload_device(
                        pen_node_id,
                        device_id,
                        member_gen,
                        &status.machine.node_id,
                        "mux host_status",
                    )
                    .map_err(MuxFetchOutcome::Error)?;
                    if matches!(
                        self.record_host_status(
                            pen_node_id,
                            device_id,
                            member_gen,
                            current_obs_seq,
                            conn.hello.clone(),
                            &status,
                            bytes_in,
                            bytes_out,
                            count_as_activity,
                        ),
                        RecordStatusOutcome::InvalidIncarnation
                    ) {
                        return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
                    }
                    if let Some(delta) = resp.stopped_away_delta.as_ref() {
                        self.ingest_stopped_away_delta(device_id, delta);
                    }
                    self.observe_live_heads(pen_node_id, device_id, member_gen, &status);
                    return Ok(status);
                }
                Err(PeerStatusError::Unreachable(reason)) => {
                    // Evict this dead connection from the pool; if we reused a stale stream, retry once on a fresh dial.
                    let removed = {
                        let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
                        if pool
                            .conns
                            .get(pen_node_id)
                            .is_some_and(|cur| Arc::ptr_eq(cur, &conn))
                        {
                            pool.conns.remove(pen_node_id)
                        } else {
                            None
                        }
                    };
                    drop(removed);
                    if reused && attempt == 0 {
                        continue;
                    }
                    return Err(MuxFetchOutcome::Error(PeerStatusError::Unreachable(reason)));
                }
                Err(other) => return Err(MuxFetchOutcome::Error(other)),
            }
        }
        Err(MuxFetchOutcome::Error(PeerStatusError::Unreachable(
            "multiplexed peer stream unavailable".into(),
        )))
    }

    #[allow(clippy::too_many_arguments)] // reason: each argument is part of one host-status request (moved unchanged)
    pub(super) async fn fetch_host_status_legacy(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        obs_seq: u64,
        tracker: &RemoteAttemptTracker,
        target: &ServiceTarget,
        count_as_activity: bool,
    ) -> Result<PeerHostStatus, PeerStatusError> {
        let slot = self
            .admit_rpc_slot(pen_node_id, device_id, member_gen, Some(tracker))
            .await?;
        self.fetch_host_status_legacy_admitted(
            pen_node_id,
            device_id,
            member_gen,
            obs_seq,
            target,
            count_as_activity,
            slot,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)] // reason: each argument is part of one host-status request (moved unchanged)
    pub(super) async fn fetch_host_status_legacy_admitted(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        obs_seq: u64,
        target: &ServiceTarget,
        count_as_activity: bool,
        slot: goat2_mesh::connect::DialSlot,
    ) -> Result<PeerHostStatus, PeerStatusError> {
        let (hello, status, payload_bytes) = self
            .fetch_one_shot_peer_json_admitted::<PeerHostStatus>(
                pen_node_id,
                device_id,
                member_gen,
                target,
                OneShotRpcSpec {
                    path: PEER_HOST_STATUS_PATH,
                    rpc_name: "host_status",
                    required_capability: None,
                    close_error: PeerCloseError::Unsupported(
                        "remote host closed before returning status",
                    ),
                    unreadable_msg: "remote host returned an unreadable status payload",
                },
                |s| &s.machine.node_id,
                &slot,
            )
            .await?;
        if matches!(
            self.record_host_status(
                pen_node_id,
                device_id,
                member_gen,
                obs_seq,
                hello,
                &status,
                payload_bytes,
                0,
                count_as_activity,
            ),
            RecordStatusOutcome::InvalidIncarnation
        ) {
            return Err(PeerStatusError::NotFound);
        }
        self.observe_live_heads(pen_node_id, device_id, member_gen, &status);
        Ok(status)
    }
}
