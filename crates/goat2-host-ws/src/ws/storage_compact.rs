//! `compact_storage` (Settings > Storage > Compact storage, and `goat2 doctor --storage` while
//! the host runs): one cold-storage pass over this host's idle threads, the same
//! [run_cold_pass] the background maintenance runs. One pass at a time; each works for at most
//! [MAX_WORK] and reports the idle threads it did not reach. A pass that reached every idle
//! thread then compacts the search index ([SEARCH_WORK]).
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use goat2_contracts::StorageCompaction;
use tokio::sync::Semaphore;

use crate::store::{ColdBackoff, ColdPassLimits, ThreadStore, cold_policy_for_days, run_cold_pass};

/// Work time of one pass; checked between threads.
const MAX_WORK: Duration = Duration::from_secs(10);
/// Time the search index gets for its FTS5 optimize, vacuum and WAL truncation once a pass has
/// reached every idle thread (a step past it rolls back and changes nothing).
const SEARCH_WORK: Duration = Duration::from_secs(10);
/// How long past [MAX_WORK] the answer waits for the thread being compacted when time ran out
/// (one thread packs at most 256 MiB). The client waits 60 s in all.
const FINISH_GRACE: Duration = Duration::from_secs(40);
static PASSES: OnceLock<Semaphore> = OnceLock::new();

pub(super) async fn compact(
    store: Arc<dyn ThreadStore>,
    search: Option<Arc<crate::search::SearchIndex>>,
    dry_run: bool,
    min_idle_days: Option<u32>,
) -> Result<StorageCompaction, crate::api::CommandError> {
    run(
        PASSES.get_or_init(|| Semaphore::new(1)),
        store,
        search,
        dry_run,
        min_idle_days,
        MAX_WORK,
    )
    .await
}

async fn run(
    passes: &'static Semaphore,
    store: Arc<dyn ThreadStore>,
    search: Option<Arc<crate::search::SearchIndex>>,
    dry_run: bool,
    min_idle_days: Option<u32>,
    work: Duration,
) -> Result<StorageCompaction, crate::api::CommandError> {
    let err =
        |message: String| crate::api::command_error(crate::api::Reason::NotAvailable, message);
    let permit = passes
        .try_acquire()
        .map_err(|_| err("storage compaction is already running".into()))?;
    let deadline = Instant::now() + work;
    let task = tokio::task::spawn_blocking(move || {
        // Held until the pass ends, even when the answer below gave up waiting.
        let _permit = permit;
        let pass = run_cold_pass(
            &*store,
            &cold_policy_for_days(min_idle_days),
            ColdPassLimits {
                max_threads: usize::MAX,
                deadline: Some(deadline),
            },
            dry_run,
            &mut ColdBackoff::default(),
            &|| false,
        );
        // The search index once the threads are done (a doctor run repeats passes until then).
        // Manual compaction runs unconditionally and updates `last_compacted_at` on completion
        // so the periodic background compaction schedule does not immediately repeat it.
        if let (Ok(totals), Some(index)) = (&pass, search)
            && !dry_run
            && totals.remaining == 0
        {
            match index.compact_storage(SEARCH_WORK) {
                Ok(report) => tracing::info!(
                    bytes_before = report.bytes_before,
                    bytes_after = report.bytes_after,
                    finished = report.finished,
                    "search index compaction"
                ),
                Err(why) => tracing::info!(%why, "search index compaction skipped"),
            }
        }
        pass
    });
    let finish_by = tokio::time::Instant::from_std(deadline + FINISH_GRACE);
    match tokio::time::timeout_at(finish_by, task).await {
        Err(_) => Err(err(
            "storage compaction is still finishing a thread; measure again in a minute".into(),
        )),
        Ok(Err(_)) => Err(err("storage compaction failed".into())),
        Ok(Ok(Err(why))) => Err(err(format!("storage cannot be compacted now: {why}"))),
        Ok(Ok(Ok(totals))) => {
            if !dry_run {
                tracing::info!(
                    candidates = totals.candidates,
                    compacted = totals.threads_compacted,
                    skipped = totals.threads_skipped,
                    failed = totals.threads_failed,
                    remaining = totals.remaining,
                    log_bytes_before = totals.log_bytes_before,
                    log_bytes_after = totals.log_bytes_after,
                    loose_files_removed = totals.loose_files_removed,
                    "storage compaction pass"
                );
            }
            Ok(totals)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::LaneAStore;

    #[tokio::test]
    async fn one_pass_at_a_time_and_a_dry_run_changes_nothing() {
        static ONE: Semaphore = Semaphore::const_new(1);
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(store);
        let held = ONE.try_acquire().unwrap();
        let busy = run(&ONE, store.clone(), None, false, None, MAX_WORK).await;
        assert!(
            matches!(&busy, Err(e) if e.message.contains("already running")),
            "{busy:?}"
        );
        drop(held);
        let dry = run(&ONE, store.clone(), None, true, Some(0), MAX_WORK)
            .await
            .unwrap();
        assert!(dry.dry_run);
        assert_eq!((dry.candidates, dry.threads_compacted), (0, 0));
        let real = run(&ONE, store, None, false, None, MAX_WORK).await.unwrap();
        assert!(!real.dry_run);
        assert_eq!(ONE.available_permits(), 1);
    }
}
