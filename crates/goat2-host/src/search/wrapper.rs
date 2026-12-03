//! [SearchingStore]: the thread store with search indexing on every write, and the host's search
//! entry points.

use std::sync::Arc;

use goat2_contracts::{LogEvent, LogLine, ThreadCard, ThreadCreated, ThreadId};

use super::{
    Delivered, Progress, SearchError, SearchIndex, SearchRequest, SearchResult, SearchResults,
    delivered_texts,
};
use crate::store::{Appended, CardsAfter, StoreResult, ThreadStore};

/// The thread store with search indexing on every write (see the module docs). Reads pass
/// through unchanged.
pub struct SearchingStore {
    inner: Arc<dyn ThreadStore>,
    index: Arc<SearchIndex>,
}

impl SearchingStore {
    pub fn new(inner: Arc<dyn ThreadStore>, index: Arc<SearchIndex>) -> Self {
        Self { inner, index }
    }

    pub fn index(&self) -> &Arc<SearchIndex> {
        &self.index
    }

    pub fn inner(&self) -> &Arc<dyn ThreadStore> {
        &self.inner
    }

    /// The waiting inputs' texts before an append that may deliver some (read from the fold the
    /// store keeps in memory), so a delivery whose `input.accepted` the index lacks still
    /// becomes searchable in that append.
    fn delivered(&self, id: &ThreadId, events: Option<&[LogEvent]>) -> Delivered {
        let delivers = events.is_none_or(|events| {
            events
                .iter()
                .any(|e| matches!(e, LogEvent::RunStarted(_) | LogEvent::InputDelivered(_)))
        });
        if !delivers {
            return Delivered::new();
        }
        self.inner
            .fold(id)
            .map(|fold| delivered_texts(&fold))
            .unwrap_or_default()
    }

    fn indexed(
        &self,
        id: &ThreadId,
        delivered: &Delivered,
        appended: StoreResult<Appended>,
    ) -> StoreResult<Appended> {
        if let Ok(appended) = &appended {
            self.index.appended(&*self.inner, id, appended, delivered);
        }
        appended
    }

    fn indexed_opt(
        &self,
        id: &ThreadId,
        delivered: &Delivered,
        appended: StoreResult<Option<Appended>>,
    ) -> StoreResult<Option<Appended>> {
        if let Ok(Some(appended)) = &appended {
            self.index.appended(&*self.inner, id, appended, delivered);
        }
        appended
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
        let delivered = self.delivered(id, Some(&events));
        self.indexed(
            id,
            &delivered,
            self.inner.append_recovery_checked(id, boundary, events),
        )
    }

    fn append_recovery_decided(
        &self,
        id: &ThreadId,
        boundary: &goat2_contracts::ThreadCursor,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        // Do not read the fold inside build: the checked store holds its slot lock there.
        let delivered = self.delivered(id, None);
        let appended = self.inner.append_recovery_decided(id, boundary, build);
        self.indexed_opt(id, &delivered, appended)
    }

    fn index_epoch(&self) -> goat2_contracts::Epoch {
        self.inner.index_epoch()
    }

    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        self.indexed(id, &Delivered::new(), self.inner.create(id, created))
    }

    fn restore_from_staged_dir(
        &self,
        id: &ThreadId,
        staged_dir: &std::path::Path,
    ) -> StoreResult<ThreadCard> {
        let card = self.inner.restore_from_staged_dir(id, staged_dir)?;
        if let (Ok(lines), Some(fold)) = (self.inner.read_after(id, 0), self.inner.fold(id)) {
            self.index.appended(
                &*self.inner,
                id,
                &Appended {
                    card: card.clone(),
                    fold,
                    lines,
                },
                &Delivered::new(),
            );
        }
        Ok(card)
    }

    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        let delivered = self.delivered(id, Some(&events));
        self.indexed(id, &delivered, self.inner.append(id, events))
    }

    fn append_if(
        &self,
        id: &ThreadId,
        expected: &goat2_contracts::ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let delivered = self.delivered(id, Some(&events));
        self.indexed_opt(id, &delivered, self.inner.append_if(id, expected, events))
    }

    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        // The events are built under the thread's write lock: look at them there and take the
        // waiting inputs' texts only for a batch that delivers one (the fold is not changing
        // while the lock is held).
        let mut delivered = Delivered::new();
        let mut decide = |card: &ThreadCard| {
            let events = build(card);
            delivered = self.delivered(id, Some(&events));
            events
        };
        let appended = self.inner.append_decided(id, &mut decide);
        self.indexed_opt(id, &delivered, appended)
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

    // Never the trait's fallback: that copies and sorts every card, and mark_read asks under the
    // host command lock.
    fn card_head(&self) -> u64 {
        self.inner.card_head()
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
        self.index.remove(id);
        Ok(())
    }

    fn delete_seq(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        let (seq, result) = self.inner.delete_seq(id);
        if seq.is_some() {
            self.index.remove(id);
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
