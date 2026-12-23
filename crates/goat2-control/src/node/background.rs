use super::*;

/// Applies election pauses in the node's own runtime: off while a pause runs, back on when the
/// latest one ends.
pub(super) async fn pause_task(
    raft: Raft,
    mut paused: tokio::sync::watch::Receiver<(u64, std::time::Duration)>,
) {
    loop {
        if paused.changed().await.is_err() {
            return;
        }
        loop {
            let (generation, length) = *paused.borrow_and_update();
            raft.runtime_config().elect(false);
            tokio::select! {
                _ = tokio::time::sleep(length) => {
                    if paused.borrow().0 == generation {
                        raft.runtime_config().elect(true);
                        break;
                    }
                }
                changed = paused.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

/// A witness never campaigns in the normal course, but it can be the only voter left holding the
/// newest entries (the leader crashed right after replicating to it): then it refuses every vote
/// from the campaigner and nobody could ever lead. So after `3 x election_max_ms` without a
/// leader (longer than any campaigner needs, see [`ControlTimings::leaderless_ms`]) it runs one
/// election itself, and as leader it hands over at once to a voter that has caught up.
pub(super) async fn witness_watch(id: NodeId, raft: Raft, timings: ControlTimings) {
    let leaderless = std::time::Duration::from_millis(timings.leaderless_ms());
    let heartbeat = std::time::Duration::from_millis(timings.heartbeat_ms);
    let between_tries = std::time::Duration::from_millis(timings.election_max_ms);
    let started = tokio::time::Instant::now();
    let mut last_try: Option<tokio::time::Instant> = None;
    let mut tick = tokio::time::interval(heartbeat);
    loop {
        tick.tick().await;
        // One election or hand-over attempt per election timeout at most (a transfer pending in
        // openraft must not be restarted every tick).
        if last_try.is_some_and(|t| t.elapsed() < between_tries) {
            continue;
        }
        let m = raft.metrics().borrow_watched().clone();
        if m.state == ServerState::Leader {
            // Hand over to a voter that is caught up and acknowledged within two heartbeats.
            let membership = m.membership_config.membership();
            let fresh = |voter: &NodeId| {
                m.heartbeat
                    .as_ref()
                    .and_then(|h| h.get(voter).cloned().flatten())
                    .is_some_and(|t| t.elapsed() < heartbeat * 2)
            };
            let target = m.replication.as_ref().and_then(|r| {
                r.iter()
                    .filter(|(voter, _)| {
                        **voter != id && membership.voter_ids().any(|v| v == **voter)
                    })
                    .find(|(voter, matched)| {
                        matched.map(|l| l.index()) >= m.last_log_index && fresh(voter)
                    })
                    .map(|(voter, _)| *voter)
            });
            if let Some(to) = target {
                last_try = Some(tokio::time::Instant::now());
                let _ = raft.trigger().transfer_leader(to).await;
            }
            continue;
        }
        // A follower keeps naming its last leader after that one is gone: go by the last contact,
        // or, never contacted since this node started, by how long it has been up.
        let quiet = match m.last_leader_contact.as_ref() {
            Some(t) => t.elapsed() >= leaderless,
            None => started.elapsed() >= leaderless,
        };
        // A Candidate too: a lost vote reply would otherwise leave it waiting forever, since its
        // own election timer is off.
        if matches!(m.state, ServerState::Follower | ServerState::Candidate) && quiet {
            last_try = Some(tokio::time::Instant::now());
            let _ = raft.trigger().elect(true).await;
        }
    }
}

/// Tells the transport who votes and who learns, from the first configuration on, and passes a
/// peer's return on to openraft, whose replication waits out a delay of its own.
pub(super) async fn watch_peers(
    raft: Raft,
    transport: Arc<dyn DynTransport>,
    mut returned: tokio::sync::mpsc::Receiver<NodeId>,
) {
    let mut metrics = raft.server_metrics();
    let mut seen = None;
    loop {
        let (state, members) = {
            let m = metrics.borrow_and_update();
            (m.state, m.membership_config.clone())
        };
        if state == ServerState::Shutdown {
            return;
        }
        if members.log_id().is_some() && seen != *members.log_id() {
            seen = *members.log_id();
            let voters: std::collections::BTreeSet<NodeId> = members.voter_ids().collect();
            let others = members.nodes().map(|(id, _)| *id);
            let learners = others.filter(|id| !voters.contains(id)).collect();
            transport.peers_changed(&PeerRoles { voters, learners });
            let _ = raft.trigger().reset_backoff([]).await;
        }
        tokio::select! {
            changed = metrics.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            Some(peer) = returned.recv() => {
                let _ = raft.trigger().reset_backoff([peer]).await;
            }
        }
    }
}

/// Writes [`Command::TermStart`] once per term this node leads, as soon as it leads, so lease
/// grace starts at the new leader's first commit and not at its first application command.
pub(super) async fn write_term_starts(
    raft: Raft,
    clock: Clock,
    leaderless_ms: u64,
    started: tokio::sync::watch::Sender<u64>,
) {
    let mut metrics = raft.metrics();
    let mut written: Option<u64> = None;
    let term_start = Command::TermStart { leaderless_ms };
    loop {
        let m = metrics.borrow_watched().clone();
        if m.state == ServerState::Leader && written != Some(m.current_term) {
            // Refused until a quorum has acknowledged the new leader (CheckQuorum): retry while
            // this node still leads this term.
            match raft
                .client_write(ControlEntry::new(clock(), &term_start))
                .await
            {
                Ok(_) => {
                    written = Some(m.current_term);
                    started.send_replace(m.current_term);
                }
                Err(_) => {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    continue;
                }
            }
        }
        if metrics.changed().await.is_err() {
            return;
        }
    }
}
