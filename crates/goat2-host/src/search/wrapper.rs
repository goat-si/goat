//! [SearchingStore]: the thread store with search indexing on every write, and the host's search
//! entry points.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

use goat2_contracts::{LogEvent, LogLine, ThreadCard, ThreadCreated, ThreadId};

use super::{Progress, SearchError, SearchIndex, SearchRequest, SearchResult, SearchResults};
use crate::store::{Appended, CardsAfter, StoreResult, ThreadStore};

/// The thread store with search indexing on every write (see the module docs). Reads pass
/// through unchanged.
pub struct SearchingStore {
    inner: Arc<dyn ThreadStore>,
    index: Arc<SearchIndex>,
    notify: Option<mpsc::SyncSender<ThreadId>>,
    overflow: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

// Notifications are hints, not the source of truth. A full queue coalesces into one durable-log
// reconciliation; no append ever waits for the index or for space in this queue.
pub(super) const INDEX_QUEUE_CAPACITY: usize = 128;
const INDEX_RETRY_DELAY: Duration = Duration::from_secs(1);

impl SearchingStore {
    pub fn new(inner: Arc<dyn ThreadStore>, index: Arc<SearchIndex>) -> Self {
        let (tx, rx) = mpsc::sync_channel(INDEX_QUEUE_CAPACITY);
        let overflow = Arc::new(AtomicBool::new(false));
        let worker_store = inner.clone();
        let worker_index = index.clone();
        let worker_overflow = overflow.clone();
        let worker = std::thread::Builder::new().name("search-indexer".into()).spawn(move || {
            let mut retry_after = std::time::Instant::now();
            loop {
                match rx.recv_timeout(INDEX_RETRY_DELAY) {
                    Ok(id) => {
                        if let Err(why) = worker_index.reconcile_thread(&*worker_store, &id) {
                            tracing::warn!(thread = %id, %why, "search indexing failed; retrying durable logs");
                            worker_overflow.store(true, Ordering::SeqCst);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if std::time::Instant::now() >= retry_after && worker_overflow.swap(false, Ordering::SeqCst) {
                    match worker_index.reconcile_all(&*worker_store) {
                        Ok(report) if report.failed == 0 => {}
                        Ok(report) => {
                            tracing::warn!(failed = report.failed, "search reconciliation failed; retrying");
                            worker_overflow.store(true, Ordering::SeqCst);
                            retry_after = std::time::Instant::now() + INDEX_RETRY_DELAY;
                        }
                        Err(why) => {
                            tracing::warn!(%why, "search reconciliation failed; retrying");
                            worker_overflow.store(true, Ordering::SeqCst);
                            retry_after = std::time::Instant::now() + INDEX_RETRY_DELAY;
                        }
                    }
                }
            }
        }).expect("could not start search indexing worker");
        Self {
            inner,
            index,
            notify: Some(tx),
            overflow,
            worker: Some(worker),
        }
    }

    pub fn index(&self) -> &Arc<SearchIndex> {
        &self.index
    }

    pub fn inner(&self) -> &Arc<dyn ThreadStore> {
        &self.inner
    }

    fn notify(&self, id: &ThreadId) {
        match self
            .notify
            .as_ref()
            .expect("search worker stopped")
            .try_send(id.clone())
        {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => self.overflow.store(true, Ordering::SeqCst),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                // The log remains authoritative and startup catch-up will recover it, but a dead
                // worker must not be mistaken for successful live indexing.
                tracing::error!(thread = %id, "search indexing worker stopped unexpectedly");
            }
        }
    }

    fn indexed(&self, id: &ThreadId, appended: StoreResult<Appended>) -> StoreResult<Appended> {
        if appended.is_ok() {
            self.notify(id);
        }
        appended
    }

    fn indexed_opt(
        &self,
        id: &ThreadId,
        appended: StoreResult<Option<Appended>>,
    ) -> StoreResult<Option<Appended>> {
        if matches!(&appended, Ok(Some(_))) {
            self.notify(id);
        }
        appended
    }
}

impl Drop for SearchingStore {
    fn drop(&mut self) {
        drop(self.notify.take());
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("search indexing worker panicked");
        }
    }
}

impl ThreadStore for SearchingStore {
    fn recovery_boundary(&self, id: &ThreadId) -> StoreResult<goat2_contracts::ThreadCursor> {
        self.inner.recovery_boundary(id)
    }

    fn recovery_scan(
        &self,
        id: &ThreadId,
        lower: &goat2_contracts::ThreadCursor,
    ) -> StoreResult<(goat2_contracts::ThreadCursor, Vec<Vec<u8>>)> {
        self.inner.recovery_scan(id, lower)
    }

    fn append_recovery_checked(
        &self,
        id: &ThreadId,
        boundary: &goat2_contracts::ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        self.indexed(id, self.inner.append_recovery_checked(id, boundary, events))
    }

    fn append_recovery_decided(
        &self,
        id: &ThreadId,
        boundary: &goat2_contracts::ThreadCursor,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let appended = self.inner.append_recovery_decided(id, boundary, build);
        self.indexed_opt(id, appended)
    }

    fn index_epoch(&self) -> goat2_contracts::Epoch {
        self.inner.index_epoch()
    }

    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        self.indexed(id, self.inner.create(id, created))
    }

    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        self.indexed(id, self.inner.append(id, events))
    }

    fn append_if(
        &self,
        id: &ThreadId,
        expected: &goat2_contracts::ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        self.indexed_opt(id, self.inner.append_if(id, expected, events))
    }

    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let appended = self.inner.append_decided(id, build);
        self.indexed_opt(id, appended)
    }

    fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
        self.inner.card(id)
    }

    fn card_checked(&self, id: &ThreadId) -> StoreResult<Option<ThreadCard>> {
        self.inner.card_checked(id)
    }

    fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
        self.inner.fold(id)
    }

    fn card_and_fold(&self, id: &ThreadId) -> Option<(ThreadCard, goat2_contracts::Fold)> {
        self.inner.card_and_fold(id)
    }

    fn fold_checked(&self, id: &ThreadId) -> StoreResult<Option<goat2_contracts::Fold>> {
        self.inner.fold_checked(id)
    }

    fn cards(&self) -> Vec<ThreadCard> {
        self.inner.cards()
    }

    fn cards_after(&self, after: Option<&goat2_contracts::CardCursor>) -> CardsAfter {
        self.inner.cards_after(after)
    }

    fn subscribe_cards(
        &self,
        after: Option<&goat2_contracts::CardCursor>,
    ) -> (
        CardsAfter,
        std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
    ) {
        self.inner.subscribe_cards(after)
    }

    fn delete(&self, id: &ThreadId) -> StoreResult<()> {
        self.inner.delete(id)?;
        self.notify(id);
        Ok(())
    }

    fn delete_seq(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        let (seq, result) = self.inner.delete_seq(id);
        if seq.is_some() {
            self.notify(id);
        }
        (seq, result)
    }

    fn thread_epoch(&self, id: &ThreadId) -> Option<goat2_contracts::Epoch> {
        self.inner.thread_epoch(id)
    }

    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.inner.last_seq(id)
    }

    fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>> {
        self.inner.read_after(id, after)
    }

    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        self.inner.read_page(id, before, limit)
    }

    fn read_page_cursor(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
        self.inner.read_page_cursor(id, before, limit)
    }

    fn read_page_sized(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<crate::store::SizedPageResult> {
        self.inner.read_page_sized(id, before, limit)
    }

    fn read_after_bounded_sized(
        &self,
        id: &ThreadId,
        after: u64,
        max_events: usize,
        max_bytes: usize,
    ) -> StoreResult<Option<Vec<(LogLine, usize)>>> {
        self.inner
            .read_after_bounded_sized(id, after, max_events, max_bytes)
    }

    fn read_after_bounded(
        &self,
        id: &ThreadId,
        after: u64,
        max_events: usize,
        max_bytes: usize,
    ) -> StoreResult<crate::store::ReadAfterBounded> {
        self.inner
            .read_after_bounded(id, after, max_events, max_bytes)
    }

    fn read_blob(&self, id: &ThreadId, blob: &goat2_contracts::BlobRef) -> StoreResult<Vec<u8>> {
        self.inner.read_blob(id, blob)
    }

    fn read_blob_bounded(
        &self,
        id: &ThreadId,
        blob: &goat2_contracts::BlobRef,
        max_bytes: usize,
    ) -> StoreResult<Vec<u8>> {
        self.inner.read_blob_bounded(id, blob, max_bytes)
    }

    fn put_blob(
        &self,
        id: &ThreadId,
        name_hint: &str,
        bytes: &[u8],
    ) -> StoreResult<goat2_contracts::BlobRef> {
        self.inner.put_blob(id, name_hint, bytes)
    }

    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<goat2_contracts::RunId>> {
        self.inner.latest_run_started(id)
    }

    fn backfill_launched_by(
        &self,
        id: &ThreadId,
        launched_by: goat2_contracts::LaunchLineage,
    ) -> StoreResult<Option<ThreadCard>> {
        self.inner.backfill_launched_by(id, launched_by)
    }

    fn index_complete(&self) -> bool {
        self.inner.index_complete()
    }

    fn flush(&self) -> StoreResult<()> {
        self.inner.flush()
    }
}

/// One search on a blocking thread (the index reads SQLite), for every caller: the UI's
/// `search_threads` frame ([super::ws]) and [crate::core::Host::search_threads].
pub async fn run_search(
    index: Arc<SearchIndex>,
    req: SearchRequest,
) -> SearchResult<SearchResults> {
    tokio::task::spawn_blocking(move || index.search(&req))
        .await
        .unwrap_or_else(|e| Err(SearchError::Store(e.to_string())))
}

/// The host's search entry points (the MCP `thread.search` entry is to call [Self::search_threads]).
impl crate::core::Host {
    /// Serve searches from `index`. Set once, at start.
    pub fn set_search(&self, index: Arc<SearchIndex>) {
        if index.peer_search_client().is_none()
            && std::env::var("GOAT2_FEDERATED_SEARCH").ok().as_deref() == Some("1")
        {
            index.set_peer_search(Arc::new(super::federated::PenPeerSearchClient::new(
                self.inner.pen_links.clone(),
            )));
        }
        let _ = self.inner.search.set(index);
    }

    pub fn search_index(&self) -> Option<&Arc<SearchIndex>> {
        self.inner.search.get()
    }

    /// Run a thread search across this host's index and connected peers; None when search is off.
    pub async fn search_threads(&self, req: SearchRequest) -> Option<SearchResult<SearchResults>> {
        let index = self.search_index()?.clone();
        let peers = index.peer_search_client();
        Some(super::federated::search_with_peers(index, peers, req).await)
    }

    /// Rebuild the index from the thread folders (maintenance, on demand); None when search is
    /// off.
    pub async fn rebuild_search(&self) -> Option<SearchResult<Progress>> {
        let index = self.search_index()?.clone();
        let store = self.store().clone();
        Some(
            tokio::task::spawn_blocking(move || index.rebuild(&*store))
                .await
                .unwrap_or_else(|e| Err(SearchError::Store(e.to_string()))),
        )
    }
}

/// Start-up catch-up, awaited before the host serves (off the async runtime). It reads only the
/// threads the index is behind (usually the few the store settled at open), and nothing outlives
/// the host holding the store lock.
pub async fn catch_up_at_start(index: Arc<SearchIndex>, store: Arc<dyn ThreadStore>) {
    match tokio::task::spawn_blocking(move || index.catch_up(&*store)).await {
        Ok(Ok(report)) => tracing::info!(?report, "search index caught up"),
        Ok(Err(why)) => tracing::warn!(%why, "search index catch-up failed"),
        Err(why) => tracing::warn!(%why, "search index catch-up stopped"),
    }
}
