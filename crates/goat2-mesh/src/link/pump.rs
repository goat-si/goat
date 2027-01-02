//! Frame-batching pump and periodic direct/primary-relay upgrade loop for [`super::run_link`].

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::Epoch;
use rand::Rng as _;

use super::{
    BATCH_MAX_FRAMES, BATCH_WINDOW, CardConn, CardSource, DIRECT_UPGRADE_INTERVAL, LinkStats,
    SourceFrame, UPGRADE_JITTER, UPGRADE_TIMEOUT, apply,
};
use crate::cards::ReplayReason;
use crate::pen::{
    CandidateTier, DialCandidate, DirectFailureDiagnostics, DirectFailureReason, ProbeRacePolicy,
    plan_probe_race,
};
use crate::remote::Feed;

/// Upper bound on backoff between repeated failed direct/primary-relay upgrade attempts.
const DIRECT_UPGRADE_MAX_INTERVAL: Duration = Duration::from_secs(600);

/// The wait before the next upgrade attempt: 1x for the first two attempts, then doubles up to
/// [DIRECT_UPGRADE_MAX_INTERVAL] so permanently relayed links do not probe every 60 s forever.
fn upgrade_wait(consecutive_failures: u32) -> Duration {
    let shift = consecutive_failures.saturating_sub(1).min(4);
    let base = DIRECT_UPGRADE_INTERVAL
        .saturating_mul(1u32 << shift)
        .min(DIRECT_UPGRADE_MAX_INTERVAL);
    base + UPGRADE_JITTER.mul_f64(rand::rng().random::<f64>())
}

/// Outcome of one upgrade attempt raced via [`execute_probe_race`].
struct UpgradeOutcome<C> {
    candidate: Option<C>,
    direct_won: bool,
    direct_diagnostics: DirectFailureDiagnostics,
}

/// Races direct-only upgrade candidates ahead of an optional primary-relay candidate using
/// [`plan_probe_race`] and [`execute_probe_race`], cancelling the losing branch as soon as a
/// winner arrives.
async fn race_upgrade<S: CardSource>(
    source: &S,
    after: (Epoch, u64),
    relay: Option<String>,
) -> UpgradeOutcome<S::Conn> {
    let mut candidates = vec![DialCandidate {
        endpoint: "direct".to_owned(),
        tier: CandidateTier::DirectLanV4,
        ewma_rtt_ms: None,
        recent_failures: 0,
    }];
    let primary_relay = relay.filter(|r| source.should_attempt_primary_relay(r));
    if let Some(ref relay_url) = primary_relay {
        candidates.push(DialCandidate::relay(relay_url.clone()));
    }
    let plan = plan_probe_race(
        &candidates,
        ProbeRacePolicy {
            max_parallel_direct: 1,
            direct_head_start: UPGRADE_TIMEOUT,
            direct_wave_stagger: Duration::ZERO,
        },
    );
    let direct_budget = plan
        .probes
        .iter()
        .find(|p| !p.candidate.tier.is_direct())
        .map_or(UPGRADE_TIMEOUT, |p| p.delay);
    let mut direct_diagnostics = DirectFailureDiagnostics::default();
    match tokio::time::timeout(direct_budget, source.open_direct_diagnosed(after.clone())).await {
        Ok(Ok(conn)) => {
            direct_diagnostics.record_success();
            return UpgradeOutcome {
                candidate: Some(conn),
                direct_won: true,
                direct_diagnostics,
            };
        }
        Ok(Err(reason)) => direct_diagnostics.record_failure(reason),
        Err(_) => direct_diagnostics.record_failure(DirectFailureReason::Timeout),
    }
    let primary = match primary_relay {
        Some(relay_url) => {
            tokio::time::timeout(UPGRADE_TIMEOUT, source.open_primary_relay(after, relay_url))
                .await
                .ok()
                .flatten()
        }
        None => None,
    };
    UpgradeOutcome {
        candidate: primary,
        direct_won: false,
        direct_diagnostics,
    }
}

/// An upgrade attempt in flight: the upgrade future, and the cursor epoch it subscribed from.
type Attempt<'a, C> = (
    std::pin::Pin<Box<dyn Future<Output = UpgradeOutcome<C>> + Send + 'a>>,
    Epoch,
);

/// Applies the connection's frames in windows until it ends (None), or until the projection wants a full replay
/// (the link then reconnects without a cursor). A replay that only fills freed places waits until `next_refill`,
/// with the connection serving on.
///
/// While the connection runs through a relay it also tries, every [DIRECT_UPGRADE_INTERVAL], to move onto a direct
/// path (PERF-P1-08), or, when none answers and the connection runs on another relay than the dialing node's primary,
/// onto the primary relay. The attempt runs beside the connection, which keeps delivering frames and answering pings,
/// and subscribes from the projection's cursor at that moment. Its candidate replaces the connection only when the
/// projection still resumes under that cursor's epoch (no replay or reset began meanwhile) and the source commits it;
/// frames the old connection delivered after that cursor arrive again on the new one and the per-card fences drop the
/// repeats. Anything else drops the candidate and the relayed connection runs on.
pub(super) async fn pump<S: CardSource>(
    feed: &mut Feed,
    conn: &mut S::Conn,
    source: &S,
    stats: &Arc<Mutex<LinkStats>>,
    next_refill: Option<tokio::time::Instant>,
) -> Option<ReplayReason> {
    let wake = feed.replay_wake();
    let upgrade_wake = source.upgrade_wake();
    let due = |reason: Option<ReplayReason>| {
        let early = next_refill.is_some_and(|at| tokio::time::Instant::now() < at);
        reason.filter(|reason| *reason != ReplayReason::Refill || !early)
    };
    let mut waiting = false;
    let mut upgrade_failures = 0u32;
    let mut try_at = tokio::time::Instant::now() + upgrade_wait(0);
    let mut attempt: Option<Attempt<'_, S::Conn>> = None;
    loop {
        let first = tokio::select! {
            frame = conn.next() => match frame { Some(frame) => frame, None => return None },
            _ = wake.notified() => {
                let wanted = feed.apply(|p| (Vec::new(), p.replay_reason()));
                if let Some(reason) = due(wanted) { return Some(reason); }
                waiting = wanted.is_some();
                continue;
            }
            _ = tokio::time::sleep_until(next_refill.unwrap_or(try_at)), if waiting => {
                waiting = false;
                if let Some(reason) = feed.apply(|p| (Vec::new(), p.replay_reason())) {
                    return Some(reason);
                }
                continue;
            }
            _ = async {
                match upgrade_wake.as_ref() {
                    Some(n) => n.notified().await,
                    None => std::future::pending::<()>().await,
                }
            }, if upgrade_wake.is_some() && attempt.is_none() => {
                if conn.relayed() {
                    upgrade_failures = 0;
                    try_at = tokio::time::Instant::now();
                }
                continue;
            }
            _ = tokio::time::sleep_until(try_at), if attempt.is_none() => {
                try_at = tokio::time::Instant::now() + upgrade_wait(upgrade_failures);
                if !conn.relayed() {
                    continue;
                }
                let Some(after) = feed.apply(|p| (Vec::new(), p.resume_from())) else {
                    continue;
                };
                stats.lock().unwrap_or_else(|p| p.into_inner()).upgrade_attempts += 1;
                let epoch = after.0.clone();
                let relay = conn.relay();
                let open = race_upgrade(source, after, relay);
                attempt = Some((Box::pin(open), epoch));
                continue;
            }
            outcome = async {
                match attempt.as_mut() {
                    Some((future, epoch)) => Some((future.as_mut().await, epoch.clone())),
                    None => None,
                }
            }, if attempt.is_some() => {
                let Some((outcome, epoch)) = outcome else { continue };
                attempt = None;
                let mut upgraded = false;
                let reported_direct: Result<(), DirectFailureReason> = if let Some(mut candidate) =
                    outcome.candidate
                {
                    let same = feed
                        .apply(|p| (Vec::new(), p.resume_from()))
                        .is_some_and(|(now, _)| now == epoch);
                    if same && source.commit_upgrade(&mut candidate) {
                        *conn = candidate;
                        let mut s = stats.lock().unwrap_or_else(|p| p.into_inner());
                        s.upgrades += 1;
                        s.direct_diagnostics.merge(&outcome.direct_diagnostics);
                        upgraded = true;
                        if outcome.direct_won {
                            Ok(())
                        } else {
                            Err(outcome
                                .direct_diagnostics
                                .last_failure
                                .unwrap_or(DirectFailureReason::DialFailed))
                        }
                    } else {
                        let mut s = stats.lock().unwrap_or_else(|p| p.into_inner());
                        if outcome.direct_won {
                            s.direct_diagnostics
                                .record_failure(DirectFailureReason::CommitRejected);
                            Err(DirectFailureReason::CommitRejected)
                        } else {
                            s.direct_diagnostics.merge(&outcome.direct_diagnostics);
                            Err(outcome
                                .direct_diagnostics
                                .last_failure
                                .unwrap_or(DirectFailureReason::DialFailed))
                        }
                    }
                } else {
                    stats
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .direct_diagnostics
                        .merge(&outcome.direct_diagnostics);
                    Err(outcome
                        .direct_diagnostics
                        .last_failure
                        .unwrap_or(DirectFailureReason::DialFailed))
                };
                source.on_direct_upgrade_outcome(reported_direct);
                upgrade_failures = if upgraded { 0 } else { upgrade_failures.saturating_add(1) };
                try_at = tokio::time::Instant::now() + upgrade_wait(upgrade_failures);
                continue;
            }
        };
        let mut batch = vec![first];
        let until = tokio::time::Instant::now() + BATCH_WINDOW;
        let mut ended = false;
        while batch.len() < BATCH_MAX_FRAMES && tokio::time::Instant::now() < until {
            match tokio::time::timeout_at(until, conn.next()).await {
                Ok(Some(frame)) => batch.push(frame),
                Ok(None) => {
                    ended = true;
                    break;
                }
                Err(_) => break,
            }
        }
        if batch
            .iter()
            .any(|frame| matches!(frame, SourceFrame::BotsChanged))
        {
            feed.bots_changed();
        }
        let mut rollups = Vec::new();
        let wanted = feed.apply(|p| {
            let mut out = Vec::new();
            for frame in batch {
                match frame {
                    SourceFrame::Rollups(frame) => rollups.push(*frame),
                    frame => out.extend(apply(p, frame)),
                }
            }
            (out, p.replay_reason())
        });
        feed.rollups(rollups);
        if let Some(reason) = due(wanted) {
            return Some(reason);
        }
        waiting = wanted.is_some();
        if ended {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::{DialGate, DialRank};
    use crate::link::{LinkError, run_link};
    use crate::remote::{RemoteCards, RemoteEvent};
    use goat2_contracts::MachineRef;
    use std::num::NonZeroUsize;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::mpsc;

    struct DiagnosedSource {
        opened: mpsc::UnboundedSender<mpsc::UnboundedSender<SourceFrame>>,
        allow_direct: Arc<AtomicBool>,
        primary_calls: Arc<AtomicUsize>,
        wake: Arc<tokio::sync::Notify>,
    }
    struct DConn(mpsc::UnboundedReceiver<SourceFrame>, bool);
    impl CardConn for DConn {
        async fn next(&mut self) -> Option<SourceFrame> {
            self.0.recv().await
        }
        fn relayed(&self) -> bool {
            self.1
        }
        fn relay(&self) -> Option<String> {
            self.1.then(|| "https://fallback.example".into())
        }
    }
    impl CardSource for DiagnosedSource {
        type Conn = DConn;
        async fn open(&mut self, _: Option<(Epoch, u64)>) -> Result<DConn, LinkError> {
            let (tx, rx) = mpsc::unbounded_channel();
            let _ = self.opened.send(tx);
            Ok(DConn(rx, true))
        }
        async fn open_direct_diagnosed(
            &self,
            _: (Epoch, u64),
        ) -> Result<DConn, DirectFailureReason> {
            if self.allow_direct.load(Ordering::SeqCst) {
                Ok(DConn(mpsc::unbounded_channel().1, false))
            } else {
                Err(DirectFailureReason::NoDirectAddress)
            }
        }
        async fn open_primary_relay(&self, _: (Epoch, u64), _: String) -> Option<DConn> {
            self.primary_calls.fetch_add(1, Ordering::SeqCst);
            None
        }
        fn upgrade_wake(&self) -> Option<Arc<tokio::sync::Notify>> {
            Some(Arc::clone(&self.wake))
        }
        fn should_attempt_primary_relay(&self, _: &str) -> bool {
            false
        }
    }

    #[tokio::test(start_paused = true)]
    async fn direct_diagnostics_record_failures_and_upgrade_wake_breaks_backoff() {
        let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
        let mut events = hub.subscribe();
        let (opened_tx, mut opened_rx) = mpsc::unbounded_channel();
        let allow_direct = Arc::new(AtomicBool::new(false));
        let primary_calls = Arc::new(AtomicUsize::new(0));
        let wake = Arc::new(tokio::sync::Notify::new());
        let stats = Arc::new(Mutex::new(LinkStats::default()));
        let task = tokio::spawn(run_link(
            hub.attach(MachineRef {
                node_id: "m".into(),
                name: "m".into(),
            })
            .unwrap(),
            DiagnosedSource {
                opened: opened_tx,
                allow_direct: Arc::clone(&allow_direct),
                primary_calls: Arc::clone(&primary_calls),
                wake: Arc::clone(&wake),
            },
            DialGate::default(),
            DialRank::Relayed,
            Arc::clone(&stats),
        ));

        let tx = opened_rx.recv().await.unwrap();
        tx.send(SourceFrame::CaughtUp {
            epoch: Epoch::new("e"),
            card_seq: 1,
        })
        .unwrap();
        while !matches!(
            events.recv().await.unwrap(),
            RemoteEvent::Changes { synced: true, .. }
        ) {}
        tokio::time::advance(DIRECT_UPGRADE_INTERVAL + UPGRADE_JITTER + Duration::from_secs(1))
            .await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        {
            let s = stats.lock().unwrap();
            assert_eq!(s.direct_diagnostics.no_direct_address, 1);
            assert_eq!(
                s.direct_diagnostics.last_failure,
                Some(DirectFailureReason::NoDirectAddress)
            );
            assert_eq!(primary_calls.load(Ordering::SeqCst), 0);
        }

        allow_direct.store(true, Ordering::SeqCst);
        wake.notify_waiters();
        tokio::time::advance(Duration::from_millis(50)).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        let s = stats.lock().unwrap().view();
        assert_eq!(s.direct_diagnostics.successes, 1);
        assert_eq!(s.upgrades, 1);
        task.abort();
    }
}
