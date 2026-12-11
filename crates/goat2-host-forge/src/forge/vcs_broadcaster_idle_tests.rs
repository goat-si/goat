//! Perf-R7: a degraded watcher's fallback `git status` polls back off while nothing changes, and a
//! host Git mutation is still published at once, without waiting for a poll
//! (docs/design/devlog/2026-12-12-perf-r7-host-idle-timers.md).

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::VcsStatusUpdateKind;
use tokio::sync::watch;

use super::tests::{LIVE_EVENT_TIMEOUT, init_repo, recv_until};
use super::{BroadcasterConfig, VcsStatusBroadcaster};
use crate::forge::git_actions::isolated_fetch::UpstreamFetchCoordinator;
use crate::forge::vcs_noisy_policy::DEFAULT_MAX_STAT_BASELINE_BUCKETS;
use crate::worktree::git::Git;

const PERIOD: Duration = Duration::from_millis(300);

async fn wait_for_poll(
    broadcaster: &VcsStatusBroadcaster,
    dir: &std::path::Path,
    after: u64,
) -> u64 {
    tokio::time::timeout(LIVE_EVENT_TIMEOUT, async {
        loop {
            let polls = broadcaster.status_resync_polls(dir);
            if polls > after {
                return polls;
            }
            // discipline-allow: test-fixed-sleep bounded poll (LIVE_EVENT_TIMEOUT cap) of a counter; nothing is read after a fixed wait
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("a fallback poll in time")
}

#[tokio::test]
async fn degraded_polls_back_off_while_quiet_and_a_host_mutation_is_published_at_once() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let (_interval_tx, interval_rx) = watch::channel(0u32);
    let broadcaster = VcsStatusBroadcaster::with_config(
        Git::default(),
        Arc::new(UpstreamFetchCoordinator::new()),
        interval_rx,
        BroadcasterConfig {
            max_linux_dir_watches: 512,
            degraded_resync_interval: PERIOD,
            max_stat_baseline_buckets: DEFAULT_MAX_STAT_BASELINE_BUCKETS,
            force_watcher_init_failure: true,
        },
    );
    let mut sub = broadcaster
        .subscribe_status(dir.path(), false)
        .await
        .expect("subscribe_status");
    let initial = sub.take_initial().expect("initial status");
    assert!(broadcaster.status_fallback_resync_active(dir.path()));

    // Three quiet polls one period apart, then the idle cadence (six periods).
    let mut polls = 0;
    for _ in 0..3 {
        polls = wait_for_poll(&broadcaster, dir.path(), polls).await;
    }
    let quiet_start = broadcaster.status_resync_polls(dir.path());
    // discipline-allow: test-fixed-sleep measures the poll rate over a real window; only an upper bound is asserted, and load can only lower the count
    tokio::time::sleep(PERIOD * 12).await;
    let quiet = broadcaster.status_resync_polls(dir.path()) - quiet_start;
    // A fixed poll (before Perf-R7) ran 12 times here; the idle cadence runs about twice. Polling goes on
    // (the degraded contract): the next wait_for_poll proves it.
    assert!(quiet <= 3, "{quiet} polls in 12 quiet periods");

    // Right after an idle poll the next one is six periods away: a host mutation must not wait for it.
    let polled = wait_for_poll(
        &broadcaster,
        dir.path(),
        broadcaster.status_resync_polls(dir.path()),
    )
    .await;
    std::fs::write(dir.path().join("src/nested/file.txt"), "bbb\n").unwrap();
    let start = Instant::now();
    broadcaster.notify_mutation(dir.path());
    let update = recv_until(&mut sub, LIVE_EVENT_TIMEOUT, |u| {
        u.revision > initial.revision
    })
    .await;
    assert_eq!(update.kind, VcsStatusUpdateKind::Local);
    assert_eq!(
        broadcaster.status_resync_polls(dir.path()),
        polled,
        "the mutation was published by a poll, {:?} after it",
        start.elapsed()
    );
}
