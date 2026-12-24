//! What the host tells the storage cleanup: which provider conversations its threads run in, and what
//! the compaction of idle threads did.

use std::sync::Arc;

use goat2_contracts::{EngineDriver, EngineRef, StorageCompaction};

use super::host_services::record_cold_tick;
use crate::core::{Host, HostOptions};
use crate::diagnostics::reclaim::{AreaReport, STALLED_AFTER};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{ColdTick, LaneAStore, ThreadStore};
use crate::test_store::created;

const ID: &str = "11111111-1111-4111-8111-111111111111";

#[tokio::test]
async fn the_cleanup_hears_of_every_threads_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    for (thread, conversation) in [("a", Some(ID)), ("b", Some(ID)), ("c", None)] {
        let mut card = created();
        card.engine_ref = conversation.map(|id| EngineRef {
            driver: EngineDriver::Antigravity,
            id: id.to_owned(),
        });
        store.create(&thread.into(), card).unwrap();
    }
    let host = Host::open(
        HostOptions::new(dir.path().to_owned(), 1, "test".into(), "test".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let context = host.storage_reclaim_context();
    assert_eq!(context.conversations.len(), 1);
    assert!(!context.conversations[ID].active);
    let newest = ["a", "b"]
        .map(|id| host.store().card(&id.into()).unwrap().updated_at)
        .into_iter()
        .max()
        .unwrap();
    let newest = chrono::DateTime::parse_from_rfc3339(&newest).unwrap();
    let newest = std::time::SystemTime::from(newest);
    assert_eq!(context.conversations[ID].updated, newest);
}

/// A thread that cannot be compacted is tried once a day. The ticks in between, and other threads
/// that are compacted meanwhile, must not hide it.
#[test]
fn a_thread_that_never_compacts_is_noticed() {
    const HOUR: u64 = 60 * 60;
    for failed in [true, false] {
        let mut report = AreaReport::default();
        for hour in 0..=72 {
            report.last_pass_at = Some(hour * HOUR);
            let stuck = u64::from(hour % 24 == 0);
            let totals = StorageCompaction {
                threads_compacted: 1,
                threads_failed: if failed { stuck } else { 0 },
                threads_skipped: if failed { 0 } else { stuck },
                ..StorageCompaction::default()
            };
            record_cold_tick(&mut report, &ColdTick::Ran(totals));
            assert_eq!(report.stuck_since, Some(0), "hour {hour}");
        }
        report.last_pass_at = Some((72 + 49) * HOUR);
        record_cold_tick(&mut report, &ColdTick::Ran(StorageCompaction::default()));
        assert_eq!(report.stuck_since, None);
    }
}

#[test]
fn compaction_that_makes_no_progress_is_counted() {
    let ran = |compacted, remaining| {
        ColdTick::Ran(StorageCompaction {
            threads_compacted: compacted,
            remaining,
            log_bytes_before: 100,
            log_bytes_after: 40,
            loose_bytes_removed: 10,
            ..StorageCompaction::default()
        })
    };
    let mut report = AreaReport {
        last_pass_at: Some(7),
        ..AreaReport::default()
    };
    record_cold_tick(&mut report, &ColdTick::Held);
    assert_eq!(report.consecutive_skips, 1);
    for _ in 0..STALLED_AFTER {
        record_cold_tick(&mut report, &ran(0, 3));
    }
    assert_eq!(report.consecutive_skips, 0);
    assert_eq!(report.consecutive_stalls, STALLED_AFTER);
    assert_eq!(report.last_progress_at, None);
    record_cold_tick(&mut report, &ran(2, 1));
    assert_eq!(report.consecutive_stalls, 0);
    assert_eq!(report.last_progress_at, Some(7));
    assert_eq!(report.bytes_reclaimed, 70);
}
