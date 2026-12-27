//! `peer_thread_counts` answers from the store's kept counts: a peer status poll copies no card.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use goat2_contracts::{
    BlobRef, CardCursor, Epoch, Fold, LogEvent, LogLine, RunId, ThreadCard, ThreadCreated, ThreadId,
};

use super::peer_thread_counts;
use crate::store::{Appended, CardsAfter, LaneAStore, StoreResult, ThreadStore};

/// Lane A's store, counting how often every card is copied out.
struct CardsCounted {
    inner: LaneAStore,
    cards_calls: AtomicUsize,
}

impl ThreadStore for CardsCounted {
    fn index_epoch(&self) -> Epoch {
        self.inner.index_epoch()
    }
    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        self.inner.create(id, created)
    }
    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        self.inner.append(id, events)
    }
    fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
        self.inner.card(id)
    }
    fn fold(&self, id: &ThreadId) -> Option<Fold> {
        self.inner.fold(id)
    }
    fn cards(&self) -> Vec<ThreadCard> {
        self.cards_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.cards()
    }
    fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter {
        self.inner.cards_after(after)
    }
    fn subscribe_cards(
        &self,
        after: Option<&CardCursor>,
    ) -> (
        CardsAfter,
        std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
    ) {
        self.inner.subscribe_cards(after)
    }
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        self.inner.read_page(id, before, limit)
    }
    fn delete(&self, id: &ThreadId) -> StoreResult<()> {
        self.inner.delete(id)
    }
    fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
        self.inner.thread_epoch(id)
    }
    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.inner.last_seq(id)
    }
    fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>> {
        self.inner.read_after(id, after)
    }
    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        self.inner.read_blob(id, blob)
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<RunId>> {
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> StoreResult<()> {
        self.inner.flush()
    }
    fn card_status_counts(&self) -> crate::store::CardStatusCounts {
        self.inner.card_status_counts()
    }
}

#[test]
fn peer_thread_counts_copy_no_card() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(CardsCounted {
        inner: LaneAStore::open(dir.path()).unwrap().0,
        cards_calls: AtomicUsize::new(0),
    });
    let created = |title: &str| -> ThreadCreated {
        serde_json::from_value(serde_json::json!({
            "kind": "user", "title": title, "followUpMode": "steer",
            "engine": {
                "providerInstanceId": "codex",
                "modelSelection": {"instanceId": "codex", "model": "m"},
                "runtimeMode": "full-access", "cwd": "/tmp"
            }
        }))
        .unwrap()
    };
    for n in 0..3 {
        store
            .create(&ThreadId::new(format!("t{n}")), created("t"))
            .unwrap();
    }
    let queued = LogEvent::InputAccepted(goat2_contracts::InputAccepted {
        context_records: Vec::new(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: "q".into(),
        from: goat2_contracts::InputSource::User,
        kind: None,
        source: None,
        request_hash: None,
        mode: goat2_contracts::InputMode::Followup,
        text: "later".into(),
        attachments: vec![],
        client_request_id: "k_q".into(),
        starts_run: false,
        model_override: None,
        quoted_message: None,
        trigger: None,
    });
    store.append(&ThreadId::new("t1"), vec![queued]).unwrap();
    store.cards_calls.store(0, Ordering::SeqCst);

    let counts = peer_thread_counts(store.as_ref());
    assert_eq!(
        store.cards_calls.load(Ordering::SeqCst),
        0,
        "a status poll must not copy every card"
    );
    assert_eq!(counts.queued, 1);
    assert_eq!(
        (counts.running, counts.waiting, counts.subagents_running),
        (0, 0, 0)
    );
}
