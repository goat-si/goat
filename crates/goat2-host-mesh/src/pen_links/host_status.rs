//! Host status: per-member fetches, unlinked probes and recording a status.

use super::*;

impl PenLinks {
    /// Fetch live [PeerHostStatus] over Pen 2 for a specific authorized `(pen_node_id, device_id)`.
    ///
    /// Reuses a persistent multiplexed `/mesh/mux` stream per peer (bounded by R5 LRU eviction and
    /// idle TTL) so repeated status queries cause zero socket churn; falls back seamlessly to the
    /// legacy one-shot `/mesh/host_status` route when a peer does not serve `/mesh/mux`.
    pub async fn fetch_host_status_for_member(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
    ) -> Result<PeerHostStatus, PeerStatusError> {
        self.fetch_host_status_for_member_inner(pen_node_id, device_id, true)
            .await
    }

    pub(super) async fn fetch_host_status_for_member_inner(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        count_as_activity: bool,
    ) -> Result<PeerHostStatus, PeerStatusError> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err(PeerStatusError::NotFound);
        }
        let (target, member_gen, known_no_mux) = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get(pen_node_id) else {
                return Err(PeerStatusError::NotFound);
            };
            let known_no_mux = m
                .last_hello
                .as_ref()
                .is_some_and(|h| !h.hello.capabilities.iter().any(|c| c == MESH_CAP_MUX));
            (
                ServiceTarget {
                    node_id: m.info.node_id.clone(),
                    noise_pub: m.info.noise_pub.clone(),
                },
                m.member_gen,
                known_no_mux,
            )
        };
        if self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
            || self.machine_enabled(device_id) != Some(true)
            || self.alerts.claimed(pen_node_id).is_some()
        {
            return Err(PeerStatusError::NotFound);
        }
        if count_as_activity {
            self.touch_member_activity(pen_node_id);
        }
        if known_no_mux {
            let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
            if !pool.stopped && pool.active_members.get(pen_node_id).copied() == Some(member_gen) {
                pool.legacy_no_mux.insert(pen_node_id.to_owned());
            }
        }
        let obs_seq = AtomicU64::new(self.next_gen());
        let tracker = RemoteAttemptTracker::default();
        // A cold stream gets its own dial budget; the round trip on a stream keeps HOST_STATUS_RPC_TIMEOUT (mux.rs)
        let deadline =
            tokio::time::Instant::now() + HOST_STATUS_DIAL_TIMEOUT + HOST_STATUS_RPC_TIMEOUT;
        let run = async {
            match self
                .fetch_host_status_via_mux(
                    pen_node_id,
                    device_id,
                    member_gen,
                    &obs_seq,
                    &tracker,
                    &target,
                    count_as_activity,
                )
                .await
            {
                Ok(status) => Ok(status),
                Err(MuxFetchOutcome::FallbackLegacy) => {
                    tracker.reset();
                    let legacy_seq = self.next_gen();
                    obs_seq.store(legacy_seq, Ordering::SeqCst);
                    self.fetch_host_status_legacy(
                        pen_node_id,
                        device_id,
                        member_gen,
                        legacy_seq,
                        &tracker,
                        &target,
                        count_as_activity,
                    )
                    .await
                }
                Err(MuxFetchOutcome::Error(err)) => Err(err),
            }
        };
        // Only mark the peer unreachable when an actual remote refusal/error arrived after gate
        // admission, OR when the remote itself failed to answer for at least
        // `MIN_REMOTE_TIMEOUT_OBSERVATION` after gate admission. Local DialGate/dial_lock delays,
        // retries, or legacy fallbacks that leave inadequate remote budget never poison a healthy peer.
        let (result, should_mark_unreachable) = match tokio::time::timeout_at(
            deadline,
            self.guard_peer_rpc(pen_node_id, device_id, member_gen, run),
        )
        .await
        {
            Ok(Ok(status)) => (Ok(status), false),
            Ok(Err(err)) => {
                let mark = matches!(err, PeerStatusError::Unreachable(_))
                    && tracker.started_at().is_some();
                (Err(err), mark)
            }
            Err(_) => {
                let mark = tracker
                    .started_at()
                    .is_some_and(|started| started.elapsed() >= MIN_REMOTE_TIMEOUT_OBSERVATION);
                (
                    Err(PeerStatusError::Unreachable(
                        "remote host status request timed out".into(),
                    )),
                    mark,
                )
            }
        };
        if should_mark_unreachable {
            self.on_rpc_unreachable(
                pen_node_id,
                device_id,
                member_gen,
                obs_seq.load(Ordering::SeqCst),
            );
        }
        result
    }

    /// One-shot reachability & status probe for a bound, Pen-online, unlinked peer.
    ///
    /// Uses `/mesh/host_status` directly (never inserts into `mux_pool` and never counts as UI
    /// activity) so R5 `max_active_links` / `active_streams` and idle eviction stay untouched.
    /// Waiting on the local shared `DialGate` is bounded separately from the remote dial timeout
    /// so local gate saturation skips the probe cleanly without falsely marking a healthy peer
    /// `MachineState::GoatOff`.
    ///
    /// Returns whether the machine answered with its status, or None when this host never asked it.
    pub(super) async fn probe_unlinked_host_status(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
    ) -> Option<bool> {
        if self.stopped.load(Ordering::SeqCst)
            || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
            || self.machine_enabled(device_id) != Some(true)
            || self.alerts.claimed(pen_node_id).is_some()
            || self.links.has_link(device_id)
        {
            return None;
        }
        let Ok(slot) = tokio::time::timeout(
            HOST_STATUS_RPC_TIMEOUT,
            self.links
                .gate()
                .admit(self.dial_rank_for_node(pen_node_id)),
        )
        .await
        else {
            return None;
        };
        if self.stopped.load(Ordering::SeqCst)
            || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
            || self.machine_enabled(device_id) != Some(true)
            || self.alerts.claimed(pen_node_id).is_some()
            || self.links.has_link(device_id)
        {
            return None;
        }
        let (target, member_gen, link_gen) = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let m = held.get(pen_node_id)?;
            if m.connected {
                return None;
            }
            (
                ServiceTarget {
                    node_id: m.info.node_id.clone(),
                    noise_pub: m.info.noise_pub.clone(),
                },
                m.member_gen,
                m.link_gen,
            )
        };
        self.set_probe_link_status(
            pen_node_id,
            device_id,
            member_gen,
            link_gen,
            MachineLinkStatus {
                phase: MachineLinkPhase::Connecting,
                retry_at: None,
                reason: None,
            },
        );
        let obs_seq = self.next_gen();
        let result = tokio::time::timeout(
            HOST_STATUS_DIAL_TIMEOUT + HOST_STATUS_RPC_TIMEOUT,
            self.guard_peer_rpc(
                pen_node_id,
                device_id,
                member_gen,
                self.fetch_host_status_legacy_admitted(
                    pen_node_id,
                    device_id,
                    member_gen,
                    obs_seq,
                    &target,
                    false,
                    slot,
                ),
            ),
        )
        .await
        .unwrap_or_else(|_| {
            Err(PeerStatusError::Unreachable(
                "unlinked host reachability probe timed out".into(),
            ))
        });
        if matches!(result, Err(PeerStatusError::Unreachable(_))) {
            self.on_rpc_unreachable(pen_node_id, device_id, member_gen, obs_seq);
        }
        self.set_probe_link_status(
            pen_node_id,
            device_id,
            member_gen,
            link_gen,
            MachineLinkStatus {
                phase: MachineLinkPhase::Idle,
                retry_at: None,
                reason: matches!(result, Err(PeerStatusError::Unreachable(_)))
                    .then_some(goat2_contracts::MachineLinkReason::Unreachable),
            },
        );
        match result {
            Ok(_) => Some(true),
            Err(PeerStatusError::NotFound) => None,
            Err(_) => Some(false),
        }
    }

    pub(super) fn set_probe_link_status(
        &self,
        node: &str,
        device: &str,
        member_gen: u64,
        link_gen: u64,
        status: MachineLinkStatus,
    ) {
        let changed = {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(m) = held.get_mut(node) {
                if m.member_gen == member_gen
                    && m.link_gen == link_gen
                    && self.bindings.node_of(device).as_deref() == Some(node)
                    && self.machine_enabled(device) == Some(true)
                    && m.link_status.as_ref() != Some(&status)
                {
                    m.link_status = Some(status);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if changed {
            self.notify_change();
        }
    }

    #[allow(clippy::too_many_arguments)] // reason: each argument is part of one host-status request (moved unchanged)
    pub(super) fn record_host_status(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        obs_seq: u64,
        hello: PeerHello,
        status: &PeerHostStatus,
        bytes_in: u64,
        bytes_out: u64,
        count_as_activity: bool,
    ) -> RecordStatusOutcome {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let seq = count_as_activity.then(|| self.next_activity_seq());
        let hash = peer_status_hash(status);
        let outcome = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !self.is_valid_rpc_incarnation_locked(pen_node_id, device_id, member_gen) {
                return RecordStatusOutcome::InvalidIncarnation;
            }
            {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                let Some(m) = held.get_mut(pen_node_id) else {
                    return RecordStatusOutcome::InvalidIncarnation;
                };
                if obs_seq <= m.reachability_seq {
                    return RecordStatusOutcome::Superseded;
                }
                m.reachability_seq = obs_seq;
                m.last_hello = Some(hello);
                m.last_seen_at = Some(now);
                let was_working = m.working();
                if status_busy(status) {
                    m.last_busy_at = Some(std::time::Instant::now());
                }
                if m.working() != was_working
                    && self.config.max_work_links > 0
                    && self.has_active_observer()
                {
                    self.work_wake.notify_one();
                }
                let quiet = !status_busy(status)
                    && hash.is_some()
                    && m.last_status_hash == hash
                    && m.last_status.as_ref().is_some_and(|held| {
                        held.threads == status.threads && held.live_heads == status.live_heads
                    });
                m.quiet_polls = if quiet {
                    m.quiet_polls.saturating_add(1)
                } else {
                    0
                };
                m.last_status_hash = hash;
                m.last_status = Some(status.clone());
                m.last_status_at = Some(std::time::Instant::now());
                m.version_mismatch = false;
                m.host_unreachable = false;
                m.rpc_failures = 0;
                if let Some(seq) = seq {
                    m.last_activity_at = std::time::Instant::now();
                    m.last_activity_seq = seq;
                }
            }
            let reported_relay_url = status
                .relay_telemetry
                .as_deref()
                .and_then(|t| t.active_relay_url.clone());
            // Record status frame bytes without trusting an unverified remote self-report to
            // mark the local transport link as relayed.
            self.record_relay_traffic(pen_node_id, bytes_in, bytes_out, None);
            self.record_reported_relay_url(pen_node_id, reported_relay_url);
            if let Some(reported_drain) = status.drain_state {
                let mut map = self.drain_states.lock().unwrap_or_else(|p| p.into_inner());
                if reported_drain == DrainState::Active {
                    map.remove(device_id);
                } else {
                    map.insert(device_id.to_owned(), reported_drain);
                }
            }
            RecordStatusOutcome::Applied
        };
        if outcome == RecordStatusOutcome::Applied {
            self.notify_change();
        }
        outcome
    }

    /// A `statusUnchanged` answer completed from the status held for the member, when that is
    /// still the one whose hash was sent; None otherwise (the caller asks again without a hash).
    pub(super) fn complete_unchanged_status(
        &self,
        pen_node_id: &str,
        sent_hash: Option<&str>,
        status: PeerHostStatus,
    ) -> Option<PeerHostStatus> {
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let m = held.get(pen_node_id)?;
        if sent_hash.is_none() || m.last_status_hash.as_deref() != sent_hash {
            return None;
        }
        Some(status.with_stable_part_of(m.last_status.as_ref()?))
    }

    /// When the status monitor next refreshes a linked member (see [STATUS_REFRESH_QUIET]).
    pub(super) fn status_refresh_interval_for(&self, pen_node_id: &str) -> Duration {
        let quiet_polls = self
            .members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .map_or(0, |m| m.quiet_polls);
        if quiet_polls < QUIET_POLLS_TO_SLOW {
            return STATUS_REFRESH_INTERVAL;
        }
        status_refresh_interval(quiet_polls, self.focus_pen_nodes().contains(pen_node_id))
    }
}

/// The status refresh cadence of a linked machine after `quiet_polls` quiet statuses in a row.
pub(super) fn status_refresh_interval(quiet_polls: u32, focused: bool) -> Duration {
    if focused || quiet_polls < QUIET_POLLS_TO_SLOW {
        STATUS_REFRESH_INTERVAL
    } else if quiet_polls < 2 * QUIET_POLLS_TO_SLOW {
        STATUS_REFRESH_QUIET
    } else {
        STATUS_REFRESH_IDLE
    }
}

impl PenLinks {
    pub(super) fn focus_pen_nodes(&self) -> HashSet<String> {
        let folded = self
            .interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .folded();
        folded
            .into_iter()
            .filter(|(_, level)| matches!(level, MachineInterest::Focus))
            .filter_map(|(device_id, _)| self.bindings.node_of(&device_id))
            .collect()
    }
}
