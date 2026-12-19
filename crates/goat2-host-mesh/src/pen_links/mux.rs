//! Mux connections and the legacy host-status fetch, with RPC incarnation guards.

use super::*;

impl PenLinks {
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
            if pool.stopped
                || pool.active_members.get(pen_node_id).copied() != Some(member_gen)
                || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
                || self.machine_enabled(device_id) != Some(true)
                || self.alerts.claimed(pen_node_id).is_some()
            {
                return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
            }
            if pool.legacy_no_mux.contains(pen_node_id) {
                return Err(MuxFetchOutcome::FallbackLegacy);
            }
            let mut drop_stale: Option<Arc<MuxPeerConn>> = None;
            if let Some(existing) = pool.conns.get(pen_node_id) {
                if !existing.is_closed()
                    && existing.hello.machine.node_id == device_id
                    && existing.member_gen == member_gen
                {
                    let conn = existing.clone();
                    drop(pool);
                    self.mux_reuses.fetch_add(1, Ordering::Relaxed);
                    return Ok((conn, true));
                }
                drop_stale = pool.conns.remove(pen_node_id);
            }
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
            if pool.stopped
                || pool.active_members.get(pen_node_id).copied() != Some(member_gen)
                || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
                || self.machine_enabled(device_id) != Some(true)
                || self.alerts.claimed(pen_node_id).is_some()
            {
                return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
            }
            if pool.legacy_no_mux.contains(pen_node_id) {
                return Err(MuxFetchOutcome::FallbackLegacy);
            }
            let mut drop_stale: Option<Arc<MuxPeerConn>> = None;
            if let Some(existing) = pool.conns.get(pen_node_id) {
                if !existing.is_closed()
                    && existing.hello.machine.node_id == device_id
                    && existing.member_gen == member_gen
                {
                    let conn = existing.clone();
                    drop(pool);
                    self.mux_reuses.fetch_add(1, Ordering::Relaxed);
                    return Ok((conn, true));
                }
                drop_stale = pool.conns.remove(pen_node_id);
            }
            let gen_now = pool.peer_gen.get(pen_node_id).copied().unwrap_or(0);
            drop(pool);
            drop(drop_stale);
            gen_now
        };

        let _slot = self
            .links
            .gate()
            .admit(self.dial_rank_for_node(pen_node_id))
            .await;
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return Err(MuxFetchOutcome::Error(PeerStatusError::NotFound));
        }
        if let Some(tracker) = tracker {
            tracker.mark_started();
        }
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
                    "mux peer hello refused: device id mismatch",
                );
                return Err(MuxFetchOutcome::Error(PeerStatusError::IdentityMismatch));
            }
            Err(HelloError::Version) => {
                self.on_rpc_version_mismatch(pen_node_id, device_id, member_gen);
                return Err(MuxFetchOutcome::Error(PeerStatusError::VersionMismatch));
            }
            Err(e) => {
                return Err(MuxFetchOutcome::Error(PeerStatusError::Unreachable(
                    e.to_string(),
                )));
            }
        };

        let seq = self.next_activity_seq();
        let conn = MuxPeerConn::from_socket(socket, hello, member_gen, seq);
        let focus_nodes = self.focus_pen_nodes();
        let mut evicted_conns: Vec<Arc<MuxPeerConn>> = Vec::new();
        {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            if pool.stopped
                || pool.active_members.get(pen_node_id).copied() != Some(member_gen)
                || pool.peer_gen.get(pen_node_id).copied().unwrap_or(0) != gen_before
                || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
                || self.machine_enabled(device_id) != Some(true)
                || self.alerts.claimed(pen_node_id).is_some()
            {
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
            let reply = tokio::time::timeout(
                HOST_STATUS_RPC_TIMEOUT,
                conn.request_with(
                    PeerMuxRequest {
                        if_status_hash: held_hash.clone(),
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
                    // Defense-in-depth: payload machine id must match the bound device id verified in mesh_hello.
                    if status.machine.node_id != device_id {
                        self.on_rpc_identity_refused(
                            pen_node_id,
                            device_id,
                            member_gen,
                            "mux host_status payload machine id did not match bound device id",
                        );
                        return Err(MuxFetchOutcome::Error(PeerStatusError::IdentityMismatch));
                    }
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
            .links
            .gate()
            .admit(self.dial_rank_for_node(pen_node_id))
            .await;
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return Err(PeerStatusError::NotFound);
        }
        tracker.mark_started();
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
        _slot: goat2_mesh::connect::DialSlot,
    ) -> Result<PeerHostStatus, PeerStatusError> {
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return Err(PeerStatusError::NotFound);
        }
        let mut socket = dial_path(&self.transport, target, PEER_HOST_STATUS_PATH)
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
                    "host_status peer hello refused: device id mismatch",
                );
                return Err(PeerStatusError::IdentityMismatch);
            }
            Err(HelloError::Version) => {
                self.on_rpc_version_mismatch(pen_node_id, device_id, member_gen);
                return Err(PeerStatusError::VersionMismatch);
            }
            Err(e) => return Err(PeerStatusError::Unreachable(e.to_string())),
        };
        let payload_text = loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => break text,
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Close(_))) | None => {
                    return Err(PeerStatusError::Unsupported(
                        "remote host closed before returning status".into(),
                    ));
                }
                Some(Ok(_)) => continue,
                Some(Err(e)) => {
                    return Err(PeerStatusError::Unreachable(e.to_string()));
                }
            }
        };
        let payload_bytes = payload_text.len() as u64;
        let status: PeerHostStatus = serde_json::from_str(&payload_text).map_err(|_| {
            PeerStatusError::Unsupported("remote host returned an unreadable status payload".into())
        })?;
        // Defense-in-depth: payload machine id must match the bound device id verified in mesh_hello.
        if status.machine.node_id != device_id {
            self.on_rpc_identity_refused(
                pen_node_id,
                device_id,
                member_gen,
                "host_status payload machine id did not match bound device id",
            );
            return Err(PeerStatusError::IdentityMismatch);
        }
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

    // Fence the entire outbound future, including time queued on the shared dial gate.
    pub(super) async fn guard_peer_rpc<T>(
        &self,
        node: &str,
        device: &str,
        generation: u64,
        future: impl Future<Output = Result<T, PeerStatusError>>,
    ) -> Result<T, PeerStatusError> {
        let mut changed = self.state_tx.subscribe();
        if !self.is_valid_rpc_incarnation(node, device, generation) {
            return Err(PeerStatusError::NotFound);
        }
        tokio::pin!(future);
        loop {
            tokio::select! {
                biased;
                result = changed.changed() => {
                    if result.is_err() || !self.is_valid_rpc_incarnation(node, device, generation) { return Err(PeerStatusError::NotFound); }
                }
                result = &mut future => {
                    let _guard = self.reconcile_lock.lock().unwrap_or_else(|p| p.into_inner());
                    let current = self.is_current_rpc_incarnation_locked(node, device, generation);
                    // The request itself can raise an identity alert. Preserve that refusal only
                    // while the same enabled binding and member incarnation still exist.
                    let allowed = current && (matches!(&result, Err(PeerStatusError::IdentityMismatch))
                        || self.alerts.claimed(node).is_none());
                    return if allowed { result } else { Err(PeerStatusError::NotFound) };
                },
            }
        }
    }

    /// Caller must hold `self.reconcile_lock`.
    pub(super) fn is_valid_rpc_incarnation_locked(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) -> bool {
        self.is_current_rpc_incarnation_locked(pen_node_id, device_id, member_gen)
            && self.alerts.claimed(pen_node_id).is_none()
    }

    /// Caller must hold `self.reconcile_lock`; identity alerts do not change membership.
    pub(super) fn is_current_rpc_incarnation_locked(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) -> bool {
        !self.stopped.load(Ordering::SeqCst)
            && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
            && self.machine_enabled(device_id) == Some(true)
            && self
                .members
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(pen_node_id)
                .is_some_and(|m| m.member_gen == member_gen)
    }

    pub(super) fn is_valid_rpc_incarnation(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) -> bool {
        let _reconcile = self
            .reconcile_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.is_valid_rpc_incarnation_locked(pen_node_id, device_id, member_gen)
    }
}
