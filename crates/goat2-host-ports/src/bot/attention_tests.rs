use std::cell::Cell;

use super::*;

#[test]
fn a_thread_deleted_while_it_is_marked_leaves_no_mark_and_is_reported_missing() {
    let dir = tempfile::tempdir().unwrap();
    let kept: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/attention.json"
    ))
    .unwrap();
    let mut gone = kept.clone();
    gone.id = ThreadId::new("gone");
    let attention = Mutex::new(Attention::default());
    // The deletion lands after the first read of the card and before the second.
    let reads_of_gone = Cell::new(0);
    let card_of = |id: &ThreadId| {
        if *id != gone.id {
            return Some(kept.clone());
        }
        reads_of_gone.set(reads_of_gone.get() + 1);
        (reads_of_gone.get() == 1).then(|| gone.clone())
    };
    let marks = [&kept, &gone].map(|card| ReadMark {
        thread_id: card.id.clone(),
        seq: 5,
    });

    let (found, missing) = mark_found_by(
        dir.path(),
        &attention,
        &card_of,
        &|_| 9,
        Reading {
            marks: marks.to_vec(),
            attended: true,
        },
    );

    assert_eq!(reads_of_gone.get(), 2);
    assert_eq!(missing, vec![gone.id.clone()]);
    let found: Vec<_> = found.into_iter().map(|(card, _)| card.id).collect();
    assert_eq!(found, vec![kept.id.clone()]);
    let a = attention.lock().unwrap();
    assert_eq!(a.read.get(&kept.id), Some(&5));
    assert!(!a.read.contains_key(&gone.id));
}

#[test]
fn serve_and_snapshot_use_thread_marks_without_scanning_disk() {
    use goat2_contracts::{
        EngineConfig, FollowUpMode, ModelSelection, RuntimeMode, ThreadCreated, ThreadKind,
    };
    use goat2_host_store::{LaneAStore, StoreResult};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ReadPageCountingStore {
        inner: LaneAStore,
        read_page_calls: AtomicUsize,
    }
    impl ThreadStore for ReadPageCountingStore {
        fn index_epoch(&self) -> goat2_contracts::Epoch {
            self.inner.index_epoch()
        }
        fn create(
            &self,
            id: &ThreadId,
            created: ThreadCreated,
        ) -> StoreResult<goat2_host_store::Appended> {
            self.inner.create(id, created)
        }
        fn append(
            &self,
            id: &ThreadId,
            events: Vec<LogEvent>,
        ) -> StoreResult<goat2_host_store::Appended> {
            self.inner.append(id, events)
        }
        fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
            self.inner.card(id)
        }
        fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
            self.inner.fold(id)
        }
        fn cards(&self) -> Vec<ThreadCard> {
            self.inner.cards()
        }
        fn cards_after(
            &self,
            after: Option<&goat2_contracts::CardCursor>,
        ) -> goat2_host_store::CardsAfter {
            self.inner.cards_after(after)
        }
        fn subscribe_cards(
            &self,
            after: Option<&goat2_contracts::CardCursor>,
        ) -> (
            goat2_host_store::CardsAfter,
            std::sync::mpsc::Receiver<goat2_host_store::StoreCardUpdate>,
        ) {
            self.inner.subscribe_cards(after)
        }
        fn delete(&self, id: &ThreadId) -> StoreResult<()> {
            self.inner.delete(id)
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
            self.read_page_calls.fetch_add(1, Ordering::SeqCst);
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
        ) -> StoreResult<(Vec<(LogLine, usize)>, bool, Option<u64>)> {
            self.inner.read_page_sized(id, before, limit)
        }
        fn read_blob(
            &self,
            id: &ThreadId,
            blob: &goat2_contracts::BlobRef,
        ) -> StoreResult<Vec<u8>> {
            self.inner.read_blob(id, blob)
        }
        fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
            self.inner.latest_checkpoint_seq(id)
        }
        fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<goat2_contracts::RunId>> {
            self.inner.latest_run_started(id)
        }
        fn rollups(&self) -> Option<goat2_host_store::Rollups<'_>> {
            self.inner.rollups()
        }
        fn flush(&self) -> StoreResult<()> {
            self.inner.flush()
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let tid = ThreadId::new("thr_marks_fast");
    {
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        store
            .create(
                &tid,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "Marks fast".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: EngineConfig {
                        additional_workspace_roots: None,
                        interaction_mode: None,
                        provider_instance_id: "codex".into(),
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "test-model".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::FullAccess,
                        cwd: "/tmp".into(),
                    },
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        store
            .append(
                &tid,
                vec![LogEvent::UserNotified(goat2_contracts::UserNotified {
                    work: None,
                    stall: None,
                    webhook: None,
                    run_id: None,
                    kind: goat2_contracts::NotifyKind::Result,
                    text: "done".into(),
                    source: None,
                })],
            )
            .unwrap();
        store.flush().unwrap();
    }
    let (reopened, _) = LaneAStore::open(dir.path()).unwrap();
    let counting = ReadPageCountingStore {
        inner: reopened,
        read_page_calls: AtomicUsize::new(0),
    };
    let attention = Mutex::new(Attention::default());
    let card = counting.card(&tid).unwrap();

    let (snap, unknown) = serve_snapshot_with(&attention, &counting, card.clone());
    assert!(
        !unknown,
        "seeded thread_marks must resolve snapshot without refresh"
    );
    assert!(
        snap.unread,
        "seeded thread_marks news > read must mark unread"
    );

    let served = serve_with(dir.path(), &attention, &counting, card);
    assert!(served.unread);
    assert_eq!(
        counting.read_page_calls.load(Ordering::SeqCst),
        0,
        "serve_with must use thread_marks without calling scan_news"
    );
}
