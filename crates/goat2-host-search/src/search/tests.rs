//! Search index tests. Cases marked v1 are lifted from GOAT v1 at `916b5ccc1b2`
//! (`ThreadSearch.test.ts`, `ThreadSearch.snippet.test.ts`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    BlobRef, CardCursor, DeliveredAs, DeliveryOutcome, EngineConfig, Epoch, Fold, FollowUpMode,
    InputAccepted, InputChanged, InputDelivered, InputId, InputMode, InputSource, ItemCompleted,
    ItemId, LogEvent, LogLine, ModelSelection, ProjectId, RunFinished, RunId, RunOutcome,
    RunStarted, RuntimeMode, ThreadCard, ThreadChanged, ThreadCreated, ThreadCursor, ThreadId,
    ThreadKind, ThreadSearchSource,
};

use super::rules::{self, MessageMatcher, build_search_snippet};
use super::{SearchIndex, SearchRequest, SearchingStore};
use crate::store::{Appended, CardsAfter, LaneAStore, StoreResult, ThreadStore};

/// Hold the same mutex used by index writes. The bounded wait releases the lock even if the
/// test fails before sending its release, preventing a stranded worker.
fn hold_index_write(
    index: Arc<SearchIndex>,
) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _guard = index.write.lock().unwrap();
        ready_tx.send(()).unwrap();
        let _ = release_rx.recv_timeout(std::time::Duration::from_secs(20));
    });
    ready_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    (release_tx, holder)
}

fn eventually_searches(index: &SearchIndex, needle: &str, id: &ThreadId) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let found = index
            .search(&SearchRequest {
                query: needle.into(),
                limit: 50,
                ..SearchRequest::default()
            })
            .unwrap()
            .matches
            .iter()
            .any(|hit| &hit.thread_id == id);
        if found {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{needle} was not indexed"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn index_lock_and_overflow_do_not_block_appends_and_reconcile_logs() {
    let dir = tempfile::tempdir().unwrap();
    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let inner: Arc<dyn ThreadStore> = Arc::new(lane);
    let index = SearchIndex::open(dir.path()).unwrap();
    index.catch_up(&*inner).unwrap();
    let a = ThreadId::from("blocked-index-a");
    let b = ThreadId::from("blocked-index-b");
    inner.create(&a, created("first", None)).unwrap();
    inner.create(&b, created("second", None)).unwrap();
    let store = Arc::new(SearchingStore::new(inner, index.clone()));
    let (release, holder) = hold_index_write(index.clone());
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let (overflow_tx, overflow_rx) = std::sync::mpsc::channel();
    let writer = {
        let store = store.clone();
        let a = a.clone();
        let b = b.clone();
        std::thread::spawn(move || {
            store
                .append(
                    &a,
                    vec![
                        input("overflow-input", "overflowuniquephrase"),
                        run_started("overflow-run", &["overflow-input"]),
                    ],
                )
                .unwrap();
            store
                .append(
                    &b,
                    vec![
                        input("other-input", "otheruniquephrase"),
                        run_started("other-run", &["other-input"]),
                    ],
                )
                .unwrap();
            done_tx.send(()).unwrap();
            for n in 0..super::wrapper::INDEX_QUEUE_CAPACITY + 2 {
                store
                    .append(&a, vec![title(&format!("title {n}"))])
                    .unwrap();
            }
            overflow_tx.send(()).unwrap();
        })
    };
    // Well under the 20 s the holder keeps the lock: appends that waited for it miss this.
    let result = done_rx.recv_timeout(std::time::Duration::from_secs(5));
    let overflowed = overflow_rx.recv_timeout(std::time::Duration::from_secs(14));
    release.send(()).unwrap();
    holder.join().unwrap();
    writer.join().unwrap();
    assert!(result.is_ok(), "durable appends waited on the index lock");
    overflowed.expect("the writes used to overflow the bounded queue did not finish");
    eventually_searches(&index, "overflowuniquephrase", &a);
    eventually_searches(&index, "otheruniquephrase", &b);
}

#[test]
fn late_append_after_incomplete_backfill_queue_is_reconciled() {
    let dir = tempfile::tempdir().unwrap();
    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let inner: Arc<dyn ThreadStore> = Arc::new(lane);
    let index = SearchIndex::open(dir.path()).unwrap();
    let store = SearchingStore::new(inner.clone(), index.clone());
    // Keep one item queued so the incomplete pass stays open after capturing its snapshot.
    inner
        .create(&ThreadId::from("backfill-seed"), created("seed", None))
        .unwrap();
    index
        .backfill_step(&*inner, &super::backfill::NoPressure, 0)
        .unwrap();
    assert!(!index.is_complete());
    let id = ThreadId::from("late-backfill-thread");
    store.create(&id, created("late", None)).unwrap();
    store
        .append(
            &id,
            vec![
                input("late-input", "latebackfillunique"),
                run_started("late-run", &["late-input"]),
            ],
        )
        .unwrap();
    index
        .backfill_step(&*inner, &super::backfill::NoPressure, 1)
        .unwrap();
    eventually_searches(&index, "latebackfillunique", &id);
    let (release, holder) = hold_index_write(index.clone());
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let rebuild = {
        let index = index.clone();
        let inner = inner.clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            index.rebuild(&*inner).unwrap();
        })
    };
    started_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    store
        .append(
            &id,
            vec![
                run_finished("late-run"),
                input("rebuild-input", "rebuilduniquephrase"),
                run_started("rebuild-run", &["rebuild-input"]),
            ],
        )
        .unwrap();
    release.send(()).unwrap();
    holder.join().unwrap();
    rebuild.join().unwrap();
    eventually_searches(&index, "latebackfillunique", &id);
    eventually_searches(&index, "rebuilduniquephrase", &id);
}

#[test]
fn restart_catches_a_durable_write_without_a_notification() {
    let dir = tempfile::tempdir().unwrap();
    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let inner: Arc<dyn ThreadStore> = Arc::new(lane);
    let index = SearchIndex::open(dir.path()).unwrap();
    index.catch_up(&*inner).unwrap();
    let id = ThreadId::from("unnotified-thread");
    inner.create(&id, created("unnotified", None)).unwrap();
    inner
        .append(
            &id,
            vec![
                input("restart-input", "restartuniquephrase"),
                run_started("restart-run", &["restart-input"]),
            ],
        )
        .unwrap();
    drop(index);
    drop(inner);

    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    let report = index.catch_up(&lane).unwrap();
    assert_eq!(report.failed, 0);
    eventually_searches(&index, "restartuniquephrase", &id);
}

/// A store over a temp folder, counted, wrapped for search; the index starts complete.
fn counted_world() -> (
    tempfile::TempDir,
    Arc<dyn ThreadStore>,
    Arc<Counting>,
    Arc<SearchIndex>,
    SearchingStore,
) {
    let dir = tempfile::tempdir().unwrap();
    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let inner: Arc<dyn ThreadStore> = Arc::new(lane);
    let counting = Arc::new(Counting::new(inner.clone()));
    let index = SearchIndex::open(dir.path()).unwrap();
    index.catch_up(&*counting).unwrap();
    let store = SearchingStore::new(counting.clone(), index.clone());
    (dir, inner, counting, index, store)
}

fn reads_of(counting: &Counting, id: &str) -> usize {
    counting.reads.lock().unwrap().get(id).copied().unwrap_or(0)
}

#[test]
fn a_thread_that_keeps_failing_to_index_is_retried_a_few_times_then_left_for_the_next_start() {
    let (_dir, inner, counting, index, store) = counted_world();
    let good = ThreadId::from("good");
    let bad = ThreadId::from("bad");
    store.create(&good, created("good plover", None)).unwrap();
    store.create(&bad, created("bad", None)).unwrap();
    assert!(index.wait_indexed(std::time::Duration::from_secs(10)));
    let lists = counting.card_lists.load(Ordering::SeqCst);
    // Lines the index never heard of, then a read failure that lasts: the next write's gap read
    // fails, and so does every retry.
    inner.append(&bad, vec![title("bad unannounced")]).unwrap();
    *counting.fail.lock().unwrap() = Some("bad".into());
    store.append(&bad, vec![title("bad sanderling")]).unwrap();
    // The live write's read and one read per retry, then nothing more.
    let expected = 1 + 3;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while reads_of(&counting, "bad") < expected {
        assert!(
            std::time::Instant::now() < deadline,
            "retries stopped early: {} reads",
            reads_of(&counting, "bad")
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert_eq!(
        reads_of(&counting, "bad"),
        expected,
        "the retries are capped"
    );
    assert_eq!(
        counting.card_lists.load(Ordering::SeqCst),
        lists,
        "a failed thread never makes the indexer list every thread"
    );
    assert_eq!(reads_of(&counting, "good"), 0);
    // Other threads keep indexing live.
    store.append(&good, vec![title("good dunlin")]).unwrap();
    eventually_searches(&index, "dunlin", &good);
    // The next start's catch-up indexes the thread once its log reads again.
    *counting.fail.lock().unwrap() = None;
    index.catch_up(&*counting).unwrap();
    eventually_searches(&index, "sanderling", &bad);
}

#[test]
fn a_missed_write_during_the_backfill_reads_only_its_own_thread() {
    let dir = tempfile::tempdir().unwrap();
    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let inner: Arc<dyn ThreadStore> = Arc::new(lane);
    let waiting = ThreadId::from("waiting");
    let busy = ThreadId::from("busy");
    inner.create(&waiting, created("waiting", None)).unwrap();
    inner.create(&busy, created("busy", None)).unwrap();
    let counting = Arc::new(Counting::new(inner.clone()));
    // A new index over existing threads: incomplete, both threads left to the backfill.
    let index = SearchIndex::open(dir.path()).unwrap();
    index.catch_up(&*counting).unwrap();
    assert!(!index.is_complete());
    let store = SearchingStore::new(counting.clone(), index.clone());
    let (release, holder) = hold_index_write(index.clone());
    for n in 0..super::wrapper::INDEX_QUEUE_CAPACITY + 2 {
        store
            .append(&busy, vec![title(&format!("busy {n}"))])
            .unwrap();
    }
    store.append(&busy, vec![title("busy grebe")]).unwrap();
    release.send(()).unwrap();
    holder.join().unwrap();
    eventually_searches(&index, "grebe", &busy);
    assert_eq!(
        reads_of(&counting, "waiting"),
        0,
        "a thread the backfill still has is not read for another thread's missed write"
    );
    assert!(!index.is_complete());
}

#[test]
fn searches_do_not_wait_for_an_indexer_that_stopped() {
    let (_dir, inner, counting, index, store) = counted_world();
    let bad = ThreadId::from("bad");
    let good = ThreadId::from("good");
    store.create(&bad, created("bad", None)).unwrap();
    store.create(&good, created("good", None)).unwrap();
    assert!(index.wait_indexed(std::time::Duration::from_secs(10)));
    inner.append(&bad, vec![title("bad unannounced")]).unwrap();
    *counting.panic.lock().unwrap() = Some("bad".into());
    // The indexer panics on this write's gap read.
    store.append(&bad, vec![title("bad knot")]).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while reads_of(&counting, "bad") == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the indexer never read"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    store.append(&good, vec![title("good godwit")]).unwrap();
    let started = std::time::Instant::now();
    index
        .search(&SearchRequest {
            query: "godwit".into(),
            ..SearchRequest::default()
        })
        .unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "a search waited {:?} for an indexer that is gone",
        started.elapsed()
    );
}

pub(super) fn created(title: &str, project: Option<&str>) -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: title.into(),
        project_id: project.map(ProjectId::new),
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
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

pub(super) fn input(id: &str, text: &str) -> LogEvent {
    LogEvent::InputAccepted(InputAccepted {
        context_records: Vec::new(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: InputId::from(id),
        from: InputSource::User,
        kind: None,
        source: None,
        request_hash: None,
        mode: InputMode::Followup,
        text: text.into(),
        attachments: Vec::new(),
        client_request_id: format!("c-{id}"),
        starts_run: false,
        model_override: None,
        quoted_message: None,
        trigger: None,
    })
}

pub(super) fn run_started(run: &str, inputs: &[&str]) -> LogEvent {
    LogEvent::RunStarted(RunStarted {
        run_id: RunId::from(run),
        input_ids: inputs.iter().map(|i| InputId::from(*i)).collect(),
        generation: 1,
        engine_ref: None,
    })
}

fn answer(thread: &ThreadId, run: &str, text: &str) -> LogEvent {
    let mut item = crate::engine::fake::assistant_item(
        thread,
        &ItemId::from(format!("i-{run}").as_str()),
        "t",
        text,
    );
    item.run_id = Some(RunId::from(run));
    LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: RunId::from(run),
        item,
        engine_locator: None,
        blob: None,
        full_item: None,
    }))
}

pub(super) fn run_finished(run: &str) -> LogEvent {
    LogEvent::RunFinished(RunFinished {
        run_id: RunId::from(run),
        outcome: RunOutcome::Completed,
        reason: None,
        token_usage: None,
        stopped_by: None,
        model_unavailable: None,
    })
}

fn title(text: &str) -> LogEvent {
    LogEvent::ThreadChanged(Box::new(ThreadChanged {
        title: Some(text.into()),
        ..ThreadChanged::default()
    }))
}

/// A thread store over a temp folder, wrapped for search, reopenable.
pub(super) struct World {
    dir: tempfile::TempDir,
    store: Option<Arc<SearchingStore>>,
    runs: usize,
}

impl World {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut world = Self {
            dir,
            store: None,
            runs: 0,
        };
        // A new host on an empty data dir: its start-up catch-up marks the new index complete.
        let index = world.open();
        index.catch_up(&**world.store().inner()).unwrap();
        assert!(index.is_complete());
        world
    }

    /// Closes the store once its writes are indexed (a host that went quiet before it stopped:
    /// dropping the store stops the indexer without finishing queued writes).
    pub(super) fn close(&mut self) {
        if let Some(store) = self.store.take() {
            assert!(
                store
                    .index()
                    .wait_indexed(std::time::Duration::from_secs(10))
            );
        }
    }

    pub(super) fn open(&mut self) -> Arc<SearchIndex> {
        self.close();
        let (lane, _) = LaneAStore::open(self.dir.path()).unwrap();
        let index = SearchIndex::open(self.dir.path()).unwrap();
        self.store = Some(Arc::new(SearchingStore::new(Arc::new(lane), index.clone())));
        index
    }

    pub(super) fn dir(&self) -> &std::path::Path {
        self.dir.path()
    }

    pub(super) fn store(&self) -> &Arc<SearchingStore> {
        self.store.as_ref().unwrap()
    }

    pub(super) fn index(&self) -> &Arc<SearchIndex> {
        self.store().index()
    }

    pub(super) fn thread(&self, id: &str, title: &str, project: Option<&str>) -> ThreadId {
        let id = ThreadId::from(id);
        self.store().create(&id, created(title, project)).unwrap();
        id
    }

    /// A person's message that ran, and the answer.
    pub(super) fn say(&mut self, thread: &ThreadId, user: &str, reply: Option<&str>) {
        self.runs += 1;
        let run = format!("r{}", self.runs);
        let inp = format!("in{}", self.runs);
        let mut events = vec![input(&inp, user), run_started(&run, &[&inp])];
        if let Some(reply) = reply {
            events.push(answer(thread, &run, reply));
        }
        events.push(run_finished(&run));
        self.store().append(thread, events).unwrap();
    }

    pub(super) fn find(&self, query: &str) -> Vec<String> {
        self.search(SearchRequest {
            query: query.into(),
            limit: 50,
            ..SearchRequest::default()
        })
        .into_iter()
        .map(|m| m.thread_id.to_string())
        .collect()
    }

    pub(super) fn search(&self, req: SearchRequest) -> Vec<super::SearchMatch> {
        self.index().search(&req).unwrap().matches
    }
}

#[test]
fn checked_decision_sees_intervening_card_and_rejects_recreated_thread() {
    let world = World::new();
    let id = world.thread("checked-decision", "before", None);
    let store = world.store();
    let boundary = store.recovery_boundary(&id).unwrap();
    store.append(&id, vec![title("intervening")]).unwrap();
    let appended = store
        .append_recovery_decided(&id, &boundary, &mut |card| {
            assert_eq!(card.title, "intervening");
            vec![title("decided")]
        })
        .unwrap()
        .unwrap();
    assert_eq!(appended.card.title, "decided");
    assert!(world.find("decided").contains(&id.to_string()));

    store.delete(&id).unwrap();
    store.create(&id, created("replacement", None)).unwrap();
    let mut called = false;
    assert!(
        store
            .append_recovery_decided(&id, &boundary, &mut |_| {
                called = true;
                vec![title("wrong incarnation")]
            })
            .is_err()
    );
    assert!(!called);
    assert_eq!(store.card(&id).unwrap().title, "replacement");
}

#[test]
fn v1_korean_japanese_chinese_and_whole_short_words() {
    // v1 ThreadSearch.test.ts:602-666 "matches Korean, Japanese, and two-character Chinese words".
    let mut w = World::new();
    let scripts = w.thread("scripts", "scripts", Some("p"));
    let drafts = w.thread("drafts", "drafts", Some("p"));
    let addresses = w.thread("addresses", "addresses", Some("p"));
    w.say(
        &scripts,
        "검색 기능을 고쳐 주세요",
        Some("the FTS index is ready"),
    );
    w.say(
        &scripts,
        "がんばって検索します",
        Some("Configure enableFTS today"),
    );
    w.say(&scripts, "明天部署到生产环境", None);
    w.say(&drafts, "hello", Some("saved two drafts and shifts"));
    w.say(&scripts, "Review Résumé indexing", None);
    w.say(&addresses, "This addresses Résumé indexing", None);
    // Short words must start a word, which camelCase and accented words do.
    for query in ["검색 기능", "がんばって", "部署", "fts", "enable"] {
        assert_eq!(w.find(query), vec![scripts.to_string()], "{query}");
    }
    // "res" inside "addresses" does not hide the accented word after it.
    let mut res = w.find("res");
    res.sort();
    assert_eq!(res, vec![addresses.to_string(), scripts.to_string()]);
    // Two-character CJK words use pair postings (too short for trigrams).
    assert_eq!(w.find("検索"), vec![scripts.to_string()]);
    assert_eq!(w.find("검색"), vec![scripts.to_string()]);
}

#[test]
fn korean_two_characters_finds_title_and_messages_newest_first() {
    // Standalone S10: "결제" finds titles and finished messages, newest first, with snippets.
    let mut w = World::new();
    let old = w.thread("old", "결제 모듈 정리", None);
    let mid = w.thread("mid", "untitled", None);
    w.say(&mid, "결제 페이지가 느려요", Some("캐시를 붙였습니다"));
    let new = w.thread("new", "deploy", None);
    w.say(&new, "배포 전에 확인", Some("결제 흐름도 확인했습니다"));
    let _miss = w.thread("miss", "다른 일", None);
    let found = w.search(SearchRequest {
        query: "결제".into(),
        limit: 50,
        ..SearchRequest::default()
    });
    let got: Vec<(&str, ThreadSearchSource, &str)> = found
        .iter()
        .map(|m| (m.thread_id.as_str(), m.source.clone(), m.snippet.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            (
                "new",
                ThreadSearchSource::Assistant,
                "결제 흐름도 확인했습니다"
            ),
            ("mid", ThreadSearchSource::User, "결제 페이지가 느려요"),
            ("old", ThreadSearchSource::Title, "결제 모듈 정리"),
        ]
    );
    let _ = old;
    // English words too.
    w.say(&new, "the checkout flow broke", None);
    assert_eq!(w.find("checkout"), vec!["new".to_owned()]);
}

#[test]
fn v1_latin_short_prefixes_across_accents() {
    // v1 ThreadSearch.test.ts:957-979.
    let mut w = World::new();
    let target = w.thread("accent", "t", None);
    w.say(&target, "École fermée à Lyon", None);
    assert_eq!(w.find("fermée ec"), vec!["accent".to_owned()]);
    assert!(w.find("fermée ce").is_empty());
    assert_eq!(w.find("fermee"), vec!["accent".to_owned()]);
}

#[test]
fn a_person_message_is_found_once_it_ran_with_its_edit_and_never_when_cancelled() {
    let w = World::new();
    let t = w.thread("t", "t", None);
    let s = w.store();
    s.append(&t, vec![input("a", "queued kestrel note")])
        .unwrap();
    assert!(
        w.find("kestrel").is_empty(),
        "a queued input is not a message yet"
    );
    s.append(
        &t,
        vec![LogEvent::InputChanged(InputChanged {
            input_id: InputId::from("a"),
            text: Some("queued osprey note".into()),
            mode: None,
            cancelled: None,
            position: None,
            starts_run: None,
        })],
    )
    .unwrap();
    s.append(&t, vec![run_started("r1", &["a"])]).unwrap();
    assert!(w.find("kestrel").is_empty());
    assert_eq!(w.find("osprey"), vec!["t".to_owned()]);
    // A steer the engine accepted is a message too.
    s.append(&t, vec![input("b", "steer heron now")]).unwrap();
    s.append(
        &t,
        vec![LogEvent::InputDelivered(InputDelivered {
            input_id: InputId::from("b"),
            run_id: RunId::from("r1"),
            delivered_as: DeliveredAs::Steer,
            outcome: DeliveryOutcome::Accepted,
        })],
    )
    .unwrap();
    assert_eq!(w.find("heron"), vec!["t".to_owned()]);
    s.append(&t, vec![run_finished("r1"), input("c", "cancel puffin")])
        .unwrap();
    s.append(
        &t,
        vec![LogEvent::InputChanged(InputChanged {
            input_id: InputId::from("c"),
            text: None,
            mode: None,
            cancelled: Some(true),
            position: None,
            starts_run: None,
        })],
    )
    .unwrap();
    s.append(&t, vec![run_started("r2", &["c"]), run_finished("r2")])
        .unwrap();
    assert!(w.find("puffin").is_empty());
    // The attachment-only placeholder is not a message (messageSearchIndex.ts:10).
    s.append(
        &t,
        vec![
            input("d", rules::ATTACHMENT_ONLY_BOOTSTRAP_PROMPT),
            run_started("r3", &["d"]),
            run_finished("r3"),
        ],
    )
    .unwrap();
    assert!(w.find("attached one or more files").is_empty());
}

#[test]
fn filters_titles_and_deletes() {
    let mut w = World::new();
    let a = w.thread("a", "Gannet migration", Some("p1"));
    let b = w.thread("b", "other", Some("p2"));
    w.say(&b, "the gannet dives", None);
    // A renamed title is found by its new name only.
    w.store()
        .append(&a, vec![title("Albatross migration")])
        .unwrap();
    assert_eq!(w.find("gannet"), vec!["b".to_owned()]);
    assert_eq!(w.find("albatross"), vec!["a".to_owned()]);
    // Project scope.
    let in_p1 = w.search(SearchRequest {
        query: "migration".into(),
        project_ids: Some(vec![ProjectId::new("p1")]),
        limit: 50,
        ..SearchRequest::default()
    });
    assert_eq!(in_p1.len(), 1);
    // Archived threads only when asked.
    w.store()
        .append(
            &b,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                archived_at: Some(Some("2026-11-29T00:00:00Z".into())),
                ..ThreadChanged::default()
            }))],
        )
        .unwrap();
    assert!(w.find("gannet").is_empty());
    let archived = w.search(SearchRequest {
        query: "gannet".into(),
        include_archived: true,
        limit: 50,
        ..SearchRequest::default()
    });
    assert_eq!(archived.len(), 1);
    assert!(archived[0].archived);
    // A deleted thread leaves the index, also when an index write of an earlier append lands
    // after the delete.
    let stale = w
        .store()
        .inner()
        .append(&a, vec![title("Albatross skua")])
        .unwrap();
    w.store().delete(&a).unwrap();
    w.index()
        .appended(&**w.store().inner(), &a, &stale, &Default::default());
    assert!(w.find("albatross").is_empty());
    assert!(w.find("skua").is_empty());
}

#[test]
fn paging_and_query_without_long_tokens() {
    let mut w = World::new();
    for n in 0..7 {
        let t = w.thread(&format!("t{n}"), "x", None);
        w.say(&t, "a common cormorant", None);
    }
    let page = w
        .index()
        .search(&SearchRequest {
            query: "cormorant".into(),
            limit: 3,
            offset: 3,
            ..SearchRequest::default()
        })
        .unwrap();
    assert_eq!(page.total, 7);
    assert_eq!(page.matches.len(), 3);
    assert_eq!(page.next_offset, Some(6));
    assert_eq!(page.matches[0].thread_id.as_str(), "t3");
    // Two Latin letters are noise, not a search (paletteSearch.ts:463).
    assert!(w.find("co").is_empty());
}

/// Counts body reads per thread.
struct Counting {
    inner: Arc<dyn ThreadStore>,
    reads: Mutex<HashMap<String, usize>>,
    order: Mutex<Vec<String>>,
    total: AtomicUsize,
    /// A thread whose reads fail.
    fail: Mutex<Option<String>>,
    /// A thread whose card read fails (a failed first-touch read).
    fail_card: Mutex<Option<String>>,
    /// A thread whose log read panics.
    panic: Mutex<Option<String>>,
    /// Calls listing every card (a whole-host pass).
    card_lists: AtomicUsize,
}

impl Counting {
    fn new(inner: Arc<dyn ThreadStore>) -> Self {
        Self {
            inner,
            reads: Mutex::new(HashMap::new()),
            order: Mutex::new(Vec::new()),
            total: AtomicUsize::new(0),
            fail: Mutex::new(None),
            fail_card: Mutex::new(None),
            panic: Mutex::new(None),
            card_lists: AtomicUsize::new(0),
        }
    }
    fn count(&self, id: &ThreadId) {
        self.total.fetch_add(1, Ordering::SeqCst);
        let mut reads = self.reads.lock().unwrap();
        let count = reads.entry(id.to_string()).or_default();
        if *count == 0 {
            self.order.lock().unwrap().push(id.to_string());
        }
        *count += 1;
    }
    /// Threads in the order of their first read.
    fn order(&self) -> Vec<String> {
        self.order.lock().unwrap().clone()
    }
    fn read_threads(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.reads.lock().unwrap().keys().cloned().collect();
        ids.sort();
        ids
    }
}

impl ThreadStore for Counting {
    fn index_epoch(&self) -> Epoch {
        self.inner.index_epoch()
    }
    fn card_checked(&self, id: &ThreadId) -> StoreResult<Option<ThreadCard>> {
        if self.fail_card.lock().unwrap().as_deref() == Some(id.as_str()) {
            return Err(crate::store::StoreError::ThreadMissing(id.to_string()));
        }
        self.inner.card_checked(id)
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
        self.card_lists.fetch_add(1, Ordering::SeqCst);
        self.inner.cards()
    }
    fn any_card(&self, pred: &mut dyn FnMut(&ThreadCard) -> bool) -> bool {
        self.inner.any_card(pred)
    }
    fn cards_where(&self, pred: &mut dyn FnMut(&ThreadCard) -> bool) -> Vec<ThreadCard> {
        self.inner.cards_where(pred)
    }
    fn local_open_asks_count(&self) -> u32 {
        self.inner.local_open_asks_count()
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
        self.count(id);
        if self.fail.lock().unwrap().as_deref() == Some(id.as_str()) {
            return Err(crate::store::StoreError::ThreadMissing(id.to_string()));
        }
        if self.panic.lock().unwrap().as_deref() == Some(id.as_str()) {
            panic!("test store: reading {id} panics");
        }
        self.inner.read_after(id, after)
    }
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        self.count(id);
        self.inner.read_page(id, before, limit)
    }
    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        self.count(id);
        self.inner.read_blob(id, blob)
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.count(id);
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<goat2_contracts::RunId>> {
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> StoreResult<()> {
        self.inner.flush()
    }
    fn append_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        self.inner.append_if(id, expected, events)
    }
}

#[test]
fn start_reads_no_thread_an_up_to_date_index_holds_and_catches_up_only_the_one_behind() {
    let mut w = World::new();
    let a = w.thread("a", "a", None);
    let b = w.thread("b", "b", None);
    w.say(&a, "first plover", Some("ok"));
    w.say(&b, "second plover", Some("ok"));
    // Up to date: the catch-up reads no thread.
    let index = w.open();
    let counting = Counting::new(w.store().inner().clone());
    let report = index.catch_up(&counting).unwrap();
    assert_eq!((report.threads, report.read), (2, 0));
    assert_eq!(counting.total.load(Ordering::SeqCst), 0);
    drop(counting);
    // Lines written past the index (as the store's own start-up settlement writes them).
    w.store()
        .inner()
        .append(
            &b,
            vec![
                input("late", "late sandpiper"),
                run_started("rl", &["late"]),
            ],
        )
        .unwrap();
    let index = w.open();
    assert!(w.find("sandpiper").is_empty());
    let counting = Counting::new(w.store().inner().clone());
    let report = index.catch_up(&counting).unwrap();
    assert_eq!(report.read, 1);
    assert_eq!(counting.read_threads(), vec!["b".to_owned()]);
    assert_eq!(w.find("sandpiper"), vec!["b".to_owned()]);
    assert_eq!(w.find("plover").len(), 2);
    drop(counting);
}

/// A pressure switch for tests.
struct Switch(std::sync::atomic::AtomicBool);

impl super::Pressure for Switch {
    fn ok(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Threads a, b, c (c updated last), then the index file deleted: a new, incomplete index.
fn world_with_lost_index() -> World {
    let mut w = World::new();
    for (id, word) in [("a", "dunlin"), ("b", "lapwing"), ("c", "avocet")] {
        let t = w.thread(id, &format!("{word} notes"), None);
        w.say(&t, &format!("a {word} flock"), Some("seen"));
    }
    w.close();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(w.dir.path().join(format!("{}{suffix}", super::FILE_NAME)));
    }
    w.open();
    w
}

#[test]
fn a_new_index_reads_nothing_at_start_and_reports_progress() {
    let w = world_with_lost_index();
    let counting = Counting::new(w.store().inner().clone());
    let report = w.index().catch_up(&counting).unwrap();
    assert_eq!((report.read, report.not_indexed), (0, 3));
    assert_eq!(
        counting.total.load(Ordering::SeqCst),
        0,
        "no log read at start"
    );
    let empty = w
        .index()
        .search(&SearchRequest {
            query: "dunlin".into(),
            ..SearchRequest::default()
        })
        .unwrap();
    assert!(empty.matches.is_empty());
    assert!(!empty.index_complete);
    assert_eq!(
        empty.progress,
        Some(super::Progress {
            indexed: 0,
            total: 3
        })
    );
}

#[test]
fn backfill_reads_newest_threads_first_once_each_and_keeps_rowids_in_recency_order() {
    let w = world_with_lost_index();
    let counting = Counting::new(w.store().inner().clone());
    w.index().catch_up(&counting).unwrap();
    let step = w
        .index()
        .backfill_step(&counting, &super::backfill::NoPressure, 2)
        .unwrap();
    assert_eq!(step, super::Step::More);
    assert_eq!(counting.order(), vec!["c".to_owned(), "b".to_owned()]);
    assert_eq!(
        w.index().progress(),
        Some(super::Progress {
            indexed: 2,
            total: 3
        })
    );
    let partial = w
        .index()
        .search(&SearchRequest {
            query: "avocet".into(),
            ..SearchRequest::default()
        })
        .unwrap();
    assert_eq!(partial.matches.len(), 1);
    assert!(!partial.index_complete);
    let step = w
        .index()
        .backfill_step(&counting, &super::backfill::NoPressure, 8)
        .unwrap();
    assert_eq!(step, super::Step::Done);
    assert_eq!(
        counting.order(),
        vec!["c".to_owned(), "b".to_owned(), "a".to_owned()]
    );
    assert!(w.index().is_complete());
    assert_eq!(w.index().progress(), None);
    // Newer threads hold higher rowids, as appends would have given them.
    let (a, b, c) = (
        w.index().rowids("a"),
        w.index().rowids("b"),
        w.index().rowids("c"),
    );
    assert!(
        a.iter().max() < b.iter().min() && b.iter().max() < c.iter().min(),
        "{a:?} {b:?} {c:?}"
    );
    for word in ["dunlin", "lapwing", "avocet"] {
        assert_eq!(w.find(word).len(), 1, "{word}");
    }
    // Found by their messages too (backfilled rowids sit below zero).
    assert_eq!(w.find("flock").len(), 3);
}

#[test]
fn backfill_pauses_while_host_pressure_is_not_ok() {
    let w = world_with_lost_index();
    let counting = Counting::new(w.store().inner().clone());
    w.index().catch_up(&counting).unwrap();
    let pressure = Switch(std::sync::atomic::AtomicBool::new(false));
    for _ in 0..3 {
        let step = w.index().backfill_step(&counting, &pressure, 8).unwrap();
        assert_eq!(step, super::Step::Paused);
    }
    assert_eq!(counting.total.load(Ordering::SeqCst), 0);
    pressure.0.store(true, Ordering::SeqCst);
    let step = w.index().backfill_step(&counting, &pressure, 8).unwrap();
    assert_eq!(step, super::Step::Done);
    assert_eq!(counting.order().len(), 3);
}

#[test]
fn a_restart_resumes_the_backfill_with_the_threads_still_missing() {
    let mut w = world_with_lost_index();
    {
        let counting = Counting::new(w.store().inner().clone());
        w.index().catch_up(&counting).unwrap();
        w.index()
            .backfill_step(&counting, &super::backfill::NoPressure, 1)
            .unwrap();
        assert_eq!(counting.order(), vec!["c".to_owned()]);
    }
    let index = w.open();
    let counting = Counting::new(w.store().inner().clone());
    let report = index.catch_up(&counting).unwrap();
    assert_eq!((report.read, report.not_indexed), (0, 2));
    assert_eq!(
        index.progress(),
        Some(super::Progress {
            indexed: 1,
            total: 3
        })
    );
    let step = index
        .backfill_step(&counting, &super::backfill::NoPressure, 8)
        .unwrap();
    assert_eq!(step, super::Step::Done);
    assert_eq!(counting.order(), vec!["b".to_owned(), "a".to_owned()]);
    drop(counting);
    // Complete across the next restart too.
    let index = w.open();
    assert!(index.is_complete());
}

#[test]
fn appends_during_the_backfill_index_without_reading_and_nothing_doubles() {
    let mut w = world_with_lost_index();
    let a = ThreadId::from("a");
    // An append to a thread the backfill has not reached: indexed now, no body read.
    w.say(&a, "a fresh grebe", None);
    assert_eq!(w.find("grebe"), vec!["a".to_owned()]);
    // The card's title is indexed with the append; the older messages wait for the backfill.
    assert_eq!(w.find("dunlin"), vec!["a".to_owned()]);
    assert!(w.find("flock").is_empty());
    let counting = Counting::new(w.store().inner().clone());
    w.index().catch_up(&counting).unwrap();
    assert_eq!(counting.total.load(Ordering::SeqCst), 0);
    w.index()
        .backfill_step(&counting, &super::backfill::NoPressure, 8)
        .unwrap();
    assert_eq!(w.find("flock").len(), 3);
    assert_eq!(w.find("grebe"), vec!["a".to_owned()]);
    let rows = w.index().rowids("a");
    let unique: std::collections::HashSet<_> = rows.iter().collect();
    assert_eq!(rows.len(), unique.len());
    // Two people's messages and one answer, each once.
    assert_eq!(rows.len(), 3);
    // An on-demand rebuild empties and refills it.
    let progress = w.index().rebuild(&counting).unwrap();
    assert_eq!(
        progress,
        super::Progress {
            indexed: 3,
            total: 3
        }
    );
    assert_eq!(w.find("grebe"), vec!["a".to_owned()]);
    assert_eq!(w.find("lapwing"), vec!["b".to_owned()]);
    drop(counting);
}

#[test]
fn an_append_after_a_failed_index_write_reads_only_the_gap() {
    let mut w = World::new();
    let t = w.thread("t", "t", None);
    w.say(&t, "one knot", None);
    // Lines the index missed (a failed write), then a normal append.
    w.store()
        .inner()
        .append(
            &t,
            vec![
                input("x", "missed turnstone"),
                run_started("rx", &["x"]),
                run_finished("rx"),
            ],
        )
        .unwrap();
    w.say(&t, "later redshank", None);
    assert_eq!(w.find("turnstone"), vec!["t".to_owned()]);
    assert_eq!(w.find("redshank"), vec!["t".to_owned()]);
}

#[test]
fn v1_snippets_start_a_few_words_before_the_match() {
    // v1 ThreadSearch.snippet.test.ts.
    let snippet = |text: &str, word: &str| {
        let chars: Vec<char> = text.chars().collect();
        let at = text[..text.find(word).unwrap()].chars().count();
        build_search_snippet(&chars, at)
    };
    let long = format!(
        "{}the NEEDLE sits here {}",
        "lead ".repeat(60),
        "tail ".repeat(60)
    );
    let cut = snippet(&long, "NEEDLE");
    assert!(cut.chars().count() <= 240);
    assert!(
        cut.starts_with("…lead lead lead the NEEDLE sits here")
            || cut.starts_with("…lead lead the NEEDLE sits here"),
        "{cut}"
    );
    assert!(cut.ends_with('…'));
    assert!(snippet(&format!("{}un café", "word\n\n  ".repeat(60)), "café").ends_with("un café"));
    assert_eq!(
        snippet(&format!("needle{}🚀 tail", " ".repeat(473)), "needle"),
        "needle 🚀…"
    );
    let plain = |t: &str| build_search_snippet(&t.chars().collect::<Vec<_>>(), 0);
    assert_eq!(
        plain("Use **bold** and `code` here"),
        "Use bold and code here"
    );
    assert_eq!(plain("Call __init__ first"), "Call __init__ first");
    assert_eq!(
        snippet(&format!("{}needle", "word ".repeat(20)), "needle"),
        "…word word word word needle"
    );
}

#[test]
fn v1_matcher_rules() {
    let m = |q: &str, t: &str| MessageMatcher::new(q).matches(&t.chars().collect::<Vec<_>>());
    // A short token must start a word: "fts" is not in "drafts" (paletteSearch.ts:520).
    assert!(m("fts", "saved two drafts").is_none());
    assert!(m("fts", "enableFTS").is_some());
    // A word beats the same letters inside a longer word (ThreadSearch.test.ts:641-661).
    assert!(m("rust", "Rust rewrite notes").unwrap().quality > 0.3);
    assert!(m("rust", "We trust the build").unwrap().quality <= 0.3);
    // Hits past the start of a hex id do not count.
    assert!(m("cafe", "commit 7cafe52bb8").is_none());
    // Words written together rank above the same words apart.
    let together = m("checkout flow", "the checkout flow broke").unwrap();
    let apart = m("checkout flow", "flow then later the checkout").unwrap();
    assert!(together.quality > apart.quality);
    assert_eq!(together.offset, 4);
    // Links read as their text; the index stores an escaped label as it reads.
    assert_eq!(
        rules::links_as_text("see [the docs](https://x.y/z) now"),
        "see the docs now"
    );
    assert_eq!(
        rules::indexed_text("open [\\_\\_init\\_\\_.py](file:///a) ok"),
        "open __init__.py ok"
    );
    assert_eq!(rules::indexed_text("it’s"), "it's");
}

/// Reproducible old-hit corpus for the CJK postings index. Run with
/// `cargo test -p goat2-host-search cjk_old_corpus -- --nocapture`.
#[test]
fn cjk_old_corpus() {
    let dir = tempfile::tempdir().unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    {
        let mut conn = index.write.lock().unwrap();
        let tx = conn.transaction().unwrap();
        for n in 0..10_000_i64 {
            let id = format!("thread-{n:05}");
            tx.execute("INSERT INTO threads (thread_id, epoch, indexed_seq, missing_to, meta_seq, title, project_id, status, updated_at, updated_ms, updated_us, archived, card_seq) VALUES (?1, 'e', 1, 0, 1, 'neutral', 'p', 'idle', '2026-01-01T00:00:00Z', ?2, ?2, 0, ?2)", rusqlite::params![id, n]).unwrap();
            for k in 0..3_i64 {
                let rowid = n * 3 + k + 1;
                let body = match rowid {
                    1 => "검색기능 kestrel",
                    2 => "部署管理 kestrel",
                    3 => "かな文字 kestrel",
                    _ => "ordinary filler",
                };
                let bigrams = super::index_pairs(&tx, rowid, body).unwrap();
                tx.execute("INSERT INTO messages (rowid, thread_id, message_id, role, created_at, text, indexed, cjk_bigrams) VALUES (?1, ?2, ?3, 'user', '2026-01-01T00:00:00Z', ?4, 1, ?5)", rusqlite::params![rowid, id, format!("m{k}"), body, bigrams]).unwrap();
                tx.execute(
                    "INSERT INTO message_search (rowid, text) VALUES (?1, ?2)",
                    rusqlite::params![rowid, body],
                )
                .unwrap();
            }
        }
        tx.commit().unwrap();
    }
    let mut counts = Vec::new();
    for query in [
        "검색",
        "部署",
        "かな",
        "검색 kestrel",
        "部署 kestrel",
        "かな kestrel",
    ] {
        let started = std::time::Instant::now();
        let result = index
            .search(&SearchRequest {
                query: query.into(),
                limit: 50,
                ..SearchRequest::default()
            })
            .unwrap();
        println!(
            "{query}: {} hits, {:.3} ms",
            result.total,
            started.elapsed().as_secs_f64() * 1000.0
        );
        counts.push(result.total);
        let expected = match query {
            "部署" | "部署 kestrel" => "m1",
            "かな" | "かな kestrel" => "m2",
            _ => "m0",
        };
        if let Some(hit) = result.matches.first() {
            assert_eq!(hit.message_id.as_deref(), Some(expected));
        }
    }
    assert_eq!(counts, [1, 1, 1, 1, 1, 1]);
    // A common pair with more than 10,000 newer matches must intersect the rare trigram,
    // and filtered-out projects must not exhaust the candidate budget.
    {
        let mut conn = index.write.lock().unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute(
            "UPDATE threads SET project_id='excluded' WHERE thread_id != 'thread-00000'",
            [],
        )
        .unwrap();
        for rowid in std::iter::once(1_i64).chain(4..10_010) {
            let body = if rowid == 1 {
                "검색기능 kestrel 검증 rareword"
            } else {
                "검증 ordinary filler"
            };
            tx.execute("DELETE FROM message_search WHERE rowid = ?1", [rowid])
                .unwrap();
            super::unindex_pairs(&tx, rowid).unwrap();
            let bigrams = super::index_pairs(&tx, rowid, body).unwrap();
            tx.execute(
                "UPDATE messages SET text = ?2, cjk_bigrams = ?3 WHERE rowid = ?1",
                rusqlite::params![rowid, body, bigrams],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO message_search(rowid, text) VALUES (?1, ?2)",
                rusqlite::params![rowid, body],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    for (query, filtered) in [("검증 rareword", false), ("검증", true)] {
        let result = index
            .search(&SearchRequest {
                query: query.into(),
                project_ids: filtered.then(|| vec![ProjectId::new("p")]),
                limit: 50,
                ..SearchRequest::default()
            })
            .unwrap();
        assert_eq!(result.total, 1, "{query}");
        assert_eq!(result.matches[0].message_id.as_deref(), Some("m0"));
    }
}

/// Part 5 done criterion 5: 10k threads, each query under 0.3 s. Run on the lane machine:
/// `cargo test --release -p goat2-host search::tests::bench_10k -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark: 10k threads, run with --release --ignored"]
fn bench_10k_threads() {
    let dir = tempfile::tempdir().unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    let no_reads = NoReads::default();
    let words = [
        "checkout",
        "flow",
        "deploy",
        "worktree",
        "merge",
        "review",
        "the",
        "and",
        "build",
        "cache",
        "결제",
        "배포",
        "확인",
        "모듈",
        "페이지",
        "스레드",
        "검색",
        "고쳐",
        "주세요",
        "sidebar",
        "snooze",
        "thread",
        "message",
        "index",
        "search",
        "trigram",
        "token",
        "query",
    ];
    let mut seed: u64 = 7;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let threads = 10_000;
    let per_thread = 20;
    let started = std::time::Instant::now();
    for n in 0..threads {
        let id = ThreadId::from(format!("thread-{n:05}").as_str());
        let mut make = created("t", Some(if n % 3 == 0 { "p1" } else { "p2" }));
        make.title = format!(
            "{} {} {n}",
            words[(next() % 28) as usize],
            words[(next() % 28) as usize]
        );
        let at = |k: u64| {
            chrono::DateTime::from_timestamp_millis(
                1_780_000_000_000 + (n as i64) * 60_000 + k as i64,
            )
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        };
        let (mut card, _) =
            goat2_thread_store::fold::initial(&id, &make, &Epoch::from("e"), 1, &at(0));
        let mut lines = vec![LogLine::new(
            1,
            at(0),
            LogEvent::ThreadCreated(Box::new(make)),
        )];
        let mut seq = 1;
        for k in 0..per_thread / 2 {
            let mut text = String::new();
            for _ in 0..40 {
                text.push_str(words[(next() % 28) as usize]);
                text.push(' ');
            }
            if next() % 500 == 0 {
                text.push_str("kestrel ");
            }
            let inp = format!("in{k}");
            let run = format!("r{k}");
            for event in [
                input(&inp, &text),
                run_started(&run, &[&inp]),
                answer(&id, &run, &text.chars().rev().collect::<String>()),
                run_finished(&run),
            ] {
                seq += 1;
                lines.push(LogLine::new(seq, at(seq), event));
            }
        }
        card.applied_seq = seq;
        card.updated_at = at(seq);
        no_reads
            .cards
            .lock()
            .unwrap()
            .insert(id.to_string(), card.clone());
        index
            .apply(&no_reads, &id, &card, Some(&lines), &Default::default())
            .unwrap();
    }
    let build = started.elapsed();
    let size = std::fs::metadata(index.path())
        .map(|m| m.len())
        .unwrap_or(0);
    println!(
        "built {threads} threads x {per_thread} messages in {:.1} s, search.sqlite {} MB",
        build.as_secs_f64(),
        size / 1_000_000
    );
    let mut worst = std::time::Duration::ZERO;
    for query in [
        "kestrel",
        "결제",
        "결제 확인",
        "checkout flow",
        "the",
        "fts",
        "sidebar 42",
        "trigram token query",
        "배포 모듈",
        "nothingmatches",
    ] {
        let mut times = Vec::new();
        let mut result = None;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            result = Some(
                index
                    .search(&SearchRequest {
                        query: query.into(),
                        limit: 50,
                        ..SearchRequest::default()
                    })
                    .unwrap(),
            );
            times.push(t.elapsed());
        }
        times.sort();
        let result = result.unwrap();
        println!(
            "{query:>22}: median {:>6.1} ms, max {:>6.1} ms, {} threads{}",
            times[2].as_secs_f64() * 1000.0,
            times[4].as_secs_f64() * 1000.0,
            result.total,
            if result.truncated { " (truncated)" } else { "" }
        );
        worst = worst.max(times[4]);
        if query == "kestrel" || query == "결제" {
            assert!(result.total > 0, "{query} must find threads");
        }
    }
    // Keep the common-case corpus and measurements above unchanged. Add one rare
    // old mixed hit afterwards to measure intersection with a common pair.
    {
        let mut conn = index.write.lock().unwrap();
        let tx = conn.transaction().unwrap();
        let rowid: i64 = tx
            .query_row(
                "SELECT min(rowid) FROM messages WHERE indexed = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let body = "결제 q9raremixedmarker";
        tx.execute("DELETE FROM message_search WHERE rowid = ?1", [rowid])
            .unwrap();
        super::unindex_pairs(&tx, rowid).unwrap();
        let bigrams = super::index_pairs(&tx, rowid, body).unwrap();
        tx.execute(
            "UPDATE messages SET text = ?2, cjk_bigrams = ?3 WHERE rowid = ?1",
            rusqlite::params![rowid, body, bigrams],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO message_search(rowid, text) VALUES (?1, ?2)",
            rusqlite::params![rowid, body],
        )
        .unwrap();
        tx.commit().unwrap();
    }
    let started = std::time::Instant::now();
    let mixed = index
        .search(&SearchRequest {
            query: "결제 q9raremixedmarker".into(),
            limit: 50,
            ..SearchRequest::default()
        })
        .unwrap();
    println!(
        "common pair + rare trigram: {} threads, {:.1} ms",
        mixed.total,
        started.elapsed().as_secs_f64() * 1000.0
    );
    assert_eq!(mixed.total, 1);
    println!("worst {:.1} ms", worst.as_secs_f64() * 1000.0);
    assert!(
        worst < std::time::Duration::from_millis(300),
        "worst {worst:?}"
    );
}

/// A store the benchmark never reads (its lines are given).
#[derive(Default)]
struct NoReads {
    /// The cards the benchmark built, for the live-thread check.
    cards: Mutex<HashMap<String, ThreadCard>>,
}

impl ThreadStore for NoReads {
    fn index_epoch(&self) -> Epoch {
        Epoch::from("e")
    }
    fn card_checked(&self, id: &ThreadId) -> StoreResult<Option<ThreadCard>> {
        Ok(self.cards.lock().unwrap().get(id.as_str()).cloned())
    }
    fn create(&self, _: &ThreadId, _: ThreadCreated) -> StoreResult<Appended> {
        unreachable!()
    }
    fn append(&self, _: &ThreadId, _: Vec<LogEvent>) -> StoreResult<Appended> {
        unreachable!()
    }
    fn card(&self, _: &ThreadId) -> Option<ThreadCard> {
        None
    }
    fn fold(&self, _: &ThreadId) -> Option<Fold> {
        None
    }
    fn cards(&self) -> Vec<ThreadCard> {
        Vec::new()
    }
    fn cards_after(&self, _: Option<&CardCursor>) -> CardsAfter {
        unreachable!()
    }
    fn card_head(&self) -> u64 {
        41
    }
    fn subscribe_cards(
        &self,
        _: Option<&CardCursor>,
    ) -> (
        CardsAfter,
        std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
    ) {
        unreachable!()
    }
    fn delete(&self, _: &ThreadId) -> StoreResult<()> {
        unreachable!()
    }
    fn thread_epoch(&self, _: &ThreadId) -> Option<Epoch> {
        // Every thread lives, in the epoch the benchmark gives its cards.
        Some(Epoch::from("e"))
    }
    fn last_seq(&self, _: &ThreadId) -> Option<u64> {
        // Every thread exists.
        Some(u64::MAX)
    }
    fn read_after(&self, _: &ThreadId, _: u64) -> StoreResult<Vec<LogLine>> {
        panic!("the benchmark gives every line")
    }
    fn read_page(&self, _: &ThreadId, _: u64, _: usize) -> StoreResult<(Vec<LogLine>, bool)> {
        panic!("the benchmark gives every line")
    }
    fn read_blob(&self, _: &ThreadId, _: &BlobRef) -> StoreResult<Vec<u8>> {
        panic!("no blobs")
    }
    fn latest_checkpoint_seq(&self, _: &ThreadId) -> StoreResult<Option<u64>> {
        Ok(None)
    }
    fn latest_run_started(&self, _: &ThreadId) -> StoreResult<Option<goat2_contracts::RunId>> {
        Ok(None)
    }
    fn flush(&self) -> StoreResult<()> {
        Ok(())
    }
}

// ---- review round 1 on ab68b06f5b ----

#[test]
fn review_1_a_prompt_delivered_while_the_backfill_reads_its_thread_is_kept() {
    let mut w = World::new();
    let q = w.thread("q", "q", None);
    w.store()
        .append(&q, vec![input("late", "queued shearwater call")])
        .unwrap();
    // The index file is lost; the queued input is in the log only.
    w.close();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(w.dir.path().join(format!("{}{suffix}", super::FILE_NAME)));
    }
    let index = w.open();
    index.catch_up(&**w.store().inner()).unwrap();
    // The backfill reads the thread, then the input runs before it commits.
    let head = w.store().last_seq(&q).unwrap();
    let snapshot = w.store().inner().read_after(&q, 0).unwrap();
    w.store()
        .append(&q, vec![run_started("r9", &["late"]), run_finished("r9")])
        .unwrap();
    let card = w.store().card(&q).unwrap();
    index
        .backfill_commit(&**w.store().inner(), &card, snapshot, head)
        .unwrap();
    assert_eq!(w.find("shearwater"), vec!["q".to_owned()]);
    let step = index
        .backfill_step(&**w.store().inner(), &super::backfill::NoPressure, 8)
        .unwrap();
    assert_eq!(step, super::Step::Done);
    assert_eq!(w.find("shearwater"), vec!["q".to_owned()]);
}

/// Message times as instants (microseconds), for order checks. The store writes RFC 3339 times without
/// trailing zeros, so the strings do not sort as times (`14.49Z` sorts after `14.496193Z`).
fn message_instants(times: Vec<String>) -> Vec<i64> {
    times
        .iter()
        .map(|t| super::parse_us(t).unwrap_or_else(|| panic!("message time {t:?} is RFC 3339")))
        .collect()
}

#[test]
fn review_3_rowids_stay_in_message_time_order_when_an_old_thread_was_updated_last() {
    let mut w = World::new();
    let old = w.thread("old", "old", None);
    for n in 0..5 {
        w.say(&old, &format!("old note {n}"), Some("ok"));
    }
    let new = w.thread("new", "new", None);
    w.say(&new, "새 검색 기능", Some("확인했습니다"));
    // The old thread is updated last (renamed), so the backfill reads it first.
    w.store().append(&old, vec![title("old renamed")]).unwrap();
    w.close();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(w.dir.path().join(format!("{}{suffix}", super::FILE_NAME)));
    }
    let index = w.open();
    let counting = Counting::new(w.store().inner().clone());
    index.catch_up(&counting).unwrap();
    index
        .backfill_step(&counting, &super::backfill::NoPressure, 8)
        .unwrap();
    assert_eq!(counting.order(), vec!["old".to_owned(), "new".to_owned()]);
    let times = message_instants(index.times_in_rowid_order());
    let mut sorted = times.clone();
    sorted.sort();
    assert_eq!(times, sorted, "rowid order is message time order");
    assert_eq!(w.find("검색"), vec!["new".to_owned()]);
    drop(counting);
}

#[test]
fn review_4_a_thread_that_fails_to_read_keeps_the_index_incomplete_until_it_is_read() {
    let mut w = world_with_lost_index();
    {
        let counting = Counting::new(w.store().inner().clone());
        *counting.fail.lock().unwrap() = Some("b".into());
        w.index().catch_up(&counting).unwrap();
        let step = w
            .index()
            .backfill_step(&counting, &super::backfill::NoPressure, 8)
            .unwrap();
        assert_eq!(step, super::Step::More, "one retry");
        let step = w
            .index()
            .backfill_step(&counting, &super::backfill::NoPressure, 8)
            .unwrap();
        assert_eq!(step, super::Step::Stalled);
        assert!(!w.index().is_complete());
        assert_eq!(
            w.index().progress(),
            Some(super::Progress {
                indexed: 2,
                total: 3
            })
        );
    }
    // The next start finds it again.
    let index = w.open();
    let counting = Counting::new(w.store().inner().clone());
    let report = index.catch_up(&counting).unwrap();
    assert_eq!(report.not_indexed, 1);
    index
        .backfill_step(&counting, &super::backfill::NoPressure, 8)
        .unwrap();
    assert_eq!(counting.order(), vec!["b".to_owned()]);
    assert!(index.is_complete());
    assert_eq!(w.find("lapwing"), vec!["b".to_owned()]);
    drop(counting);
}

#[test]
fn review_4_a_lost_table_recreates_the_file_as_incomplete() {
    let mut w = World::new();
    let t = w.thread("t", "t", None);
    w.say(&t, "a curlew", None);
    w.index().catch_up(&**w.store().inner()).unwrap();
    let path = w.index().path().to_owned();
    w.close();
    {
        let raw = rusqlite::Connection::open(&path).unwrap();
        raw.execute_batch("DROP TABLE message_search").unwrap();
    }
    let index = w.open();
    assert!(!index.is_complete());
    let counting = Counting::new(w.store().inner().clone());
    index.catch_up(&counting).unwrap();
    index
        .backfill_step(&counting, &super::backfill::NoPressure, 8)
        .unwrap();
    assert_eq!(w.find("curlew"), vec!["t".to_owned()]);
    drop(counting);
}

/// A store whose reads wait until the test lets them go. Every read waits, so a test releases
/// by dropping its sender (every read from then on passes): one `send` frees one read, and a
/// backfill that starts another read before it sees its stop flag would block forever.
struct Blocking {
    inner: Arc<dyn ThreadStore>,
    entered: Mutex<std::sync::mpsc::Sender<()>>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
    /// Block blob reads instead of log reads.
    blobs: bool,
}

impl Blocking {
    fn wait(&self) {
        let _ = self.entered.lock().unwrap().send(());
        let _ = self.release.lock().unwrap().recv();
    }
}

impl ThreadStore for Blocking {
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
        if !self.blobs {
            self.wait();
        }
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
    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        if self.blobs {
            self.wait();
        }
        self.inner.read_blob(id, blob)
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<goat2_contracts::RunId>> {
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> StoreResult<()> {
        self.inner.flush()
    }
}

#[test]
fn review_5_stop_joins_a_backfill_reading_a_thread_and_the_store_reopens() {
    let mut w = world_with_lost_index();
    w.index().catch_up(&**w.store().inner()).unwrap();
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let blocking: Arc<dyn ThreadStore> = Arc::new(Blocking {
        inner: w.store().inner().clone(),
        entered: Mutex::new(entered_tx),
        release: Mutex::new(release_rx),
        blobs: false,
    });
    let index = w.index().clone();
    index.start_backfill(
        Arc::downgrade(&blocking),
        Arc::new(super::backfill::NoPressure),
    );
    entered.recv().unwrap();
    // The host drops its store while a read is in flight, then shuts down.
    let stopper = {
        let index = index.clone();
        std::thread::spawn(move || index.stop_backfill())
    };
    drop(release);
    stopper.join().unwrap();
    drop(blocking);
    drop(index);
    w.close();
    // Nothing holds the store lock any more.
    w.open();
}

#[test]
fn review_5_stop_wakes_a_paused_backfill() {
    let w = world_with_lost_index();
    w.index().catch_up(&**w.store().inner()).unwrap();
    let store: Arc<dyn ThreadStore> = w.store().inner().clone();
    let pressure = Arc::new(Switch(std::sync::atomic::AtomicBool::new(false)));
    w.index().start_backfill(Arc::downgrade(&store), pressure);
    w.index().stop_backfill();
    assert!(!w.index().is_complete());
}

#[test]
fn review_6_a_delayed_write_of_an_older_epoch_changes_nothing() {
    let mut w = World::new();
    let t = w.thread("t", "first life", None);
    let stale = w
        .store()
        .inner()
        .append(&t, vec![title("stale petrel")])
        .unwrap();
    w.store().delete(&t).unwrap();
    let again = w.thread("t", "second life", None);
    w.say(&again, "a new gannet", None);
    let first_epoch = stale.card.epoch.clone();
    assert_ne!(Some(first_epoch), w.store().thread_epoch(&t), "a new epoch");
    w.index()
        .appended(&**w.store().inner(), &t, &stale, &Default::default());
    assert!(w.find("petrel").is_empty());
    assert_eq!(w.find("second"), vec!["t".to_owned()]);
    assert_eq!(w.find("gannet"), vec!["t".to_owned()]);
}

#[test]
fn review_7_two_latin_letters_find_titles_as_v1_match_threads() {
    let w = World::new();
    w.thread("a", "Fix CI flake", None);
    w.thread("b", "decision log", None);
    let mut got = w.find("CI");
    got.sort();
    // v1 matchThreads is a plain substring, ASCII case ignored ("ci" in "decision" too).
    assert_eq!(got, vec!["a".to_owned(), "b".to_owned()]);
    let hit = w.search(SearchRequest {
        query: "ci".into(),
        limit: 50,
        ..SearchRequest::default()
    });
    assert!(hit.iter().all(|m| m.source == ThreadSearchSource::Title));
    assert!(w.find("c").is_empty());
}

// ---- review round 2 on afe7fd1de2 ----

#[test]
fn review2_1_an_incomplete_index_reads_no_thread_behind_its_card_at_start_and_the_backfill_takes_it()
 {
    let mut w = world_with_lost_index();
    {
        let counting = Counting::new(w.store().inner().clone());
        w.index().catch_up(&counting).unwrap();
        // c is backfilled, then its log moves on past the index (the store's own lines).
        w.index()
            .backfill_step(&counting, &super::backfill::NoPressure, 1)
            .unwrap();
        assert_eq!(counting.order(), vec!["c".to_owned()]);
    }
    w.store()
        .inner()
        .append(
            &ThreadId::from("c"),
            vec![
                input("x", "late godwit"),
                run_started("rx", &["x"]),
                run_finished("rx"),
            ],
        )
        .unwrap();
    let index = w.open();
    let counting = Counting::new(w.store().inner().clone());
    let report = index.catch_up(&counting).unwrap();
    assert_eq!(
        counting.total.load(Ordering::SeqCst),
        0,
        "no read before the first cards frame"
    );
    assert_eq!((report.read, report.not_indexed), (0, 3));
    let step = index
        .backfill_step(&counting, &super::backfill::NoPressure, 8)
        .unwrap();
    assert_eq!(step, super::Step::Done);
    assert_eq!(
        counting.order(),
        vec!["c".to_owned(), "b".to_owned(), "a".to_owned()]
    );
    assert_eq!(w.find("godwit"), vec!["c".to_owned()]);
    drop(counting);
}

#[test]
fn review2_1_a_failed_read_of_a_thread_behind_its_card_keeps_the_index_incomplete() {
    let mut w = world_with_lost_index();
    {
        let counting = Counting::new(w.store().inner().clone());
        w.index().catch_up(&counting).unwrap();
        w.index()
            .backfill_step(&counting, &super::backfill::NoPressure, 1)
            .unwrap();
    }
    w.store()
        .inner()
        .append(&ThreadId::from("c"), vec![title("c renamed")])
        .unwrap();
    let index = w.open();
    let counting = Counting::new(w.store().inner().clone());
    *counting.fail.lock().unwrap() = Some("c".into());
    index.catch_up(&counting).unwrap();
    let mut step = super::Step::More;
    while step == super::Step::More {
        step = index
            .backfill_step(&counting, &super::backfill::NoPressure, 8)
            .unwrap();
    }
    assert_eq!(step, super::Step::Stalled);
    assert!(!index.is_complete());
    drop(counting);
}

#[test]
fn review2_2_a_backfill_reading_an_old_blob_does_not_hold_up_appends_of_other_threads() {
    let mut w = World::new();
    let big = w.thread("big", "big", None);
    // An answer past the 64 KB blob threshold lives in blobs/.
    let long = "kittiwake ".repeat(8_000);
    w.say(&big, "a long one", Some(&long));
    let other = w.thread("other", "other", None);
    w.close();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(w.dir.path().join(format!("{}{suffix}", super::FILE_NAME)));
    }
    let index = w.open();
    index.catch_up(&**w.store().inner()).unwrap();
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let blocking: Arc<dyn ThreadStore> = Arc::new(Blocking {
        inner: w.store().inner().clone(),
        entered: Mutex::new(entered_tx),
        release: Mutex::new(release_rx),
        blobs: true,
    });
    index.start_backfill(
        Arc::downgrade(&blocking),
        Arc::new(super::backfill::NoPressure),
    );
    entered.recv().unwrap();
    // The backfill waits inside a blob read; an append to another thread still indexes.
    let store = w.store().clone();
    let (done_tx, done) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        store
            .append(
                &other,
                vec![
                    input("o", "an unrelated razorbill"),
                    run_started("ro", &["o"]),
                ],
            )
            .unwrap();
        done_tx.send(()).unwrap();
    });
    let finished = done.recv_timeout(std::time::Duration::from_secs(10));
    drop(release);
    writer.join().unwrap();
    assert!(
        finished.is_ok(),
        "the append waited for the backfill's blob read"
    );
    index.stop_backfill();
    assert_eq!(w.find("razorbill"), vec!["other".to_owned()]);
    drop(blocking);
}

#[test]
fn review2_3_an_unreadable_card_is_not_counted_as_indexed() {
    let w = world_with_lost_index();
    let counting = Counting::new(w.store().inner().clone());
    *counting.fail_card.lock().unwrap() = Some("b".into());
    w.index().catch_up(&counting).unwrap();
    let mut step = super::Step::More;
    while step == super::Step::More {
        step = w
            .index()
            .backfill_step(&counting, &super::backfill::NoPressure, 8)
            .unwrap();
    }
    assert_eq!(step, super::Step::Stalled);
    assert!(!w.index().is_complete());
    assert_eq!(
        w.index().progress(),
        Some(super::Progress {
            indexed: 2,
            total: 3
        })
    );
}

#[test]
fn review2_5_a_start_after_the_stop_spawns_nothing() {
    let w = world_with_lost_index();
    w.index().catch_up(&**w.store().inner()).unwrap();
    w.index().stop_backfill();
    let counting = Arc::new(Counting::new(w.store().inner().clone()));
    let store: Arc<dyn ThreadStore> = counting.clone();
    w.index().start_backfill(
        Arc::downgrade(&store),
        Arc::new(super::backfill::NoPressure),
    );
    w.index().stop_backfill();
    assert_eq!(counting.total.load(Ordering::SeqCst), 0);
    assert!(!w.index().is_complete());
}

#[test]
fn review2_7_more_than_1024_messages_in_one_millisecond_keep_rowid_order() {
    let mut w = World::new();
    let t = w.thread("t", "t", None);
    let ids: Vec<String> = (0..1_100).map(|n| format!("bulk{n}")).collect();
    let mut events: Vec<LogEvent> = ids.iter().map(|id| input(id, "bulk tern")).collect();
    events.push(run_started(
        "rb",
        &ids.iter().map(String::as_str).collect::<Vec<_>>(),
    ));
    events.push(run_finished("rb"));
    w.store().append(&t, events).unwrap();
    w.say(&t, "the newest 검색", None);
    let times = message_instants(w.index().times_in_rowid_order());
    let mut sorted = times.clone();
    sorted.sort();
    assert_eq!(times, sorted);
}

// ---- review round 3 on a3353b4735 ----

/// A new index next to a thread whose prompt was accepted (queued) before the index existed.
fn world_with_a_queued_prompt_and_a_lost_index() -> World {
    let mut w = World::new();
    let q = w.thread("q", "q", None);
    w.store()
        .append(&q, vec![input("p", "queued oystercatcher question")])
        .unwrap();
    w.close();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(w.dir.path().join(format!("{}{suffix}", super::FILE_NAME)));
    }
    let index = w.open();
    index.catch_up(&**w.store().inner()).unwrap();
    assert!(!index.is_complete());
    w
}

#[test]
fn review3_1_a_queued_prompt_delivered_before_the_backfill_is_searchable_in_that_append() {
    let w = world_with_a_queued_prompt_and_a_lost_index();
    let q = ThreadId::from("q");
    w.store()
        .append(&q, vec![run_started("r1", &["p"]), run_finished("r1")])
        .unwrap();
    assert_eq!(w.find("oystercatcher"), vec!["q".to_owned()]);
    // The backfill later agrees, without doubling it.
    w.index()
        .backfill_step(&**w.store().inner(), &super::backfill::NoPressure, 8)
        .unwrap();
    assert_eq!(w.find("oystercatcher"), vec!["q".to_owned()]);
    assert_eq!(w.index().rowids("q").len(), 1);
}

#[test]
fn review3_2_a_rebuild_does_not_end_while_the_worker_holds_a_thread() {
    let w = world_with_lost_index();
    w.index().catch_up(&**w.store().inner()).unwrap();
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let blocking: Arc<dyn ThreadStore> = Arc::new(Blocking {
        inner: w.store().inner().clone(),
        entered: Mutex::new(entered_tx),
        release: Mutex::new(release_rx),
        blobs: false,
    });
    let index = w.index().clone();
    index.start_backfill(
        Arc::downgrade(&blocking),
        Arc::new(super::backfill::NoPressure),
    );
    entered.recv().unwrap();
    // The worker holds thread c inside its read; a rebuild waits for it.
    let (done_tx, done) = std::sync::mpsc::channel();
    let rebuilder = {
        let index = index.clone();
        let store = w.store().inner().clone();
        std::thread::spawn(move || {
            let progress = index.rebuild(&*store).unwrap();
            done_tx.send(progress).unwrap();
        })
    };
    assert!(
        done.recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "the rebuild ended while the worker held a thread"
    );
    // Let every later read through.
    drop(release);
    let progress = done
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    rebuilder.join().unwrap();
    assert_eq!(
        progress,
        super::Progress {
            indexed: 3,
            total: 3
        }
    );
    assert!(index.is_complete());
    for word in ["dunlin", "lapwing", "avocet", "flock"] {
        assert!(!w.find(word).is_empty(), "{word}");
    }
    index.stop_backfill();
    drop(blocking);
}

#[test]
fn review3_3_a_page_of_unknown_event_types_does_not_end_the_read() {
    let mut w = World::new();
    let t = w.thread("t", "t", None);
    w.say(&t, "an early sanderling", None);
    let head = w.store().last_seq(&t).unwrap();
    w.close();
    // Forward-compatible lines of an event type this build does not know (readers skip them).
    let log = w.dir.path().join("threads").join("t").join("goat.jsonl");
    let mut text = std::fs::read_to_string(&log).unwrap();
    for n in 1..=600u64 {
        text.push_str(&format!(
            "{{\"v\":1,\"seq\":{},\"at\":\"2026-11-29T00:00:00Z\",\"type\":\"future.thing\"}}\n",
            head + n
        ));
    }
    std::fs::write(&log, text).unwrap();
    w.open();
    let lines = w.store().read_after(&t, 0).unwrap();
    assert!(
        lines
            .iter()
            .any(|l| matches!(l.event, LogEvent::InputAccepted(_)))
    );
    w.index().rebuild(&**w.store().inner()).unwrap();
    assert_eq!(w.find("sanderling"), vec!["t".to_owned()]);
}

#[test]
fn review3_4_an_attachment_only_prompt_edited_into_text_is_searchable() {
    let w = World::new();
    let t = w.thread("t", "t", None);
    w.store()
        .append(
            &t,
            vec![input("a", rules::ATTACHMENT_ONLY_BOOTSTRAP_PROMPT)],
        )
        .unwrap();
    w.store()
        .append(
            &t,
            vec![LogEvent::InputChanged(InputChanged {
                input_id: InputId::from("a"),
                text: Some("see the attached phalarope photo".into()),
                mode: None,
                cancelled: None,
                position: None,
                starts_run: None,
            })],
        )
        .unwrap();
    w.store()
        .append(&t, vec![run_started("r1", &["a"]), run_finished("r1")])
        .unwrap();
    assert_eq!(w.find("phalarope"), vec!["t".to_owned()]);
    w.index().rebuild(&**w.store().inner()).unwrap();
    assert_eq!(w.find("phalarope"), vec!["t".to_owned()]);
}

#[test]
fn review3_5_far_past_and_far_future_times_keep_order_without_overflow() {
    let dir = tempfile::tempdir().unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    let no_reads = NoReads::default();
    let times = [
        "1960-01-01T00:00:00Z",
        "2026-11-29T00:00:00Z",
        "2300-01-01T00:00:00Z",
    ];
    for (n, at) in times.iter().enumerate() {
        let id = ThreadId::from(format!("t{n}").as_str());
        let make = created("t", None);
        let (mut card, _) = goat2_thread_store::fold::initial(&id, &make, &Epoch::from("e"), 1, at);
        let inp = format!("i{n}");
        let lines = vec![
            LogLine::new(1, (*at).to_owned(), LogEvent::ThreadCreated(Box::new(make))),
            LogLine::new(2, (*at).to_owned(), input(&inp, "a timeless murrelet")),
            LogLine::new(3, (*at).to_owned(), run_started("r", &[&inp])),
        ];
        card.applied_seq = 3;
        no_reads
            .cards
            .lock()
            .unwrap()
            .insert(id.to_string(), card.clone());
        index
            .apply(&no_reads, &id, &card, Some(&lines), &Default::default())
            .unwrap();
    }
    let in_order = index.times_in_rowid_order();
    assert_eq!(in_order, times.to_vec());
}

// ---- review round 4 on 618a013bbb ----

/// Append a line of an event type this build does not know to a closed thread's log.
fn append_unknown_line(w: &World, thread: &str, seq: u64) {
    let log = w.dir.path().join("threads").join(thread).join("goat.jsonl");
    let mut text = std::fs::read_to_string(&log).unwrap();
    text.push_str(&format!(
        "{{\"v\":1,\"seq\":{seq},\"at\":\"2026-11-29T00:00:00Z\",\"type\":\"future.thing\"}}\n"
    ));
    std::fs::write(&log, text).unwrap();
}

#[test]
fn review4_1_an_unknown_event_after_the_indexed_head_does_not_stop_indexing() {
    let mut w = World::new();
    let t = w.thread("t", "t", None);
    w.say(&t, "before the gap", None);
    let head = w.store().last_seq(&t).unwrap();
    w.close();
    append_unknown_line(&w, "t", head + 1);
    let index = w.open();
    index.catch_up(&**w.store().inner()).unwrap();
    w.say(&t, "a first whimbrel", None);
    w.say(&t, "a second whimbrel", None);
    assert_eq!(w.find("first whimbrel"), vec!["t".to_owned()]);
    assert_eq!(w.find("second whimbrel"), vec!["t".to_owned()]);
    // Up to date: the next start reads nothing.
    let index = w.open();
    let counting = Counting::new(w.store().inner().clone());
    let report = index.catch_up(&counting).unwrap();
    assert_eq!(report.read, 0);
    assert_eq!(counting.total.load(Ordering::SeqCst), 0);
    drop(counting);
}

#[test]
fn review4_1_a_backfilled_thread_ending_in_unknown_events_is_up_to_date() {
    let mut w = World::new();
    let t = w.thread("t", "t", None);
    w.say(&t, "a backfilled knot", None);
    let head = w.store().last_seq(&t).unwrap();
    w.close();
    append_unknown_line(&w, "t", head + 1);
    append_unknown_line(&w, "t", head + 2);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(w.dir.path().join(format!("{}{suffix}", super::FILE_NAME)));
    }
    let index = w.open();
    index.catch_up(&**w.store().inner()).unwrap();
    let step = index
        .backfill_step(&**w.store().inner(), &super::backfill::NoPressure, 8)
        .unwrap();
    assert_eq!(step, super::Step::Done);
    assert_eq!(w.find("knot"), vec!["t".to_owned()]);
    w.say(&t, "and a later sanderling", None);
    assert_eq!(w.find("sanderling"), vec!["t".to_owned()]);
    let index = w.open();
    let counting = Counting::new(w.store().inner().clone());
    assert_eq!(index.catch_up(&counting).unwrap().read, 0);
    drop(counting);
}

#[test]
fn review4_2_shutdown_does_not_wait_for_an_on_demand_rebuild() {
    let w = world_with_lost_index();
    w.index().catch_up(&**w.store().inner()).unwrap();
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let blocking: Arc<dyn ThreadStore> = Arc::new(Blocking {
        inner: w.store().inner().clone(),
        entered: Mutex::new(entered_tx),
        release: Mutex::new(release_rx),
        blobs: false,
    });
    let index = w.index().clone();
    // A rebuild holds the pass, waiting inside a read.
    let rebuilder = {
        let index = index.clone();
        let blocking = blocking.clone();
        std::thread::spawn(move || index.rebuild(&*blocking).map(|_| ()))
    };
    entered.recv().unwrap();
    let store: Arc<dyn ThreadStore> = w.store().inner().clone();
    index.start_backfill(
        Arc::downgrade(&store),
        Arc::new(super::backfill::NoPressure),
    );
    let (stopped_tx, stopped) = std::sync::mpsc::channel();
    let stopper = {
        let index = index.clone();
        std::thread::spawn(move || {
            index.stop_backfill();
            stopped_tx.send(()).unwrap();
        })
    };
    let prompt = stopped.recv_timeout(std::time::Duration::from_secs(5));
    drop(release);
    stopper.join().unwrap();
    rebuilder.join().unwrap().unwrap();
    assert!(prompt.is_ok(), "shutdown waited for the rebuild");
    drop(blocking);
}

// ---- review round 5 on 3d067a13b9 ----

#[test]
fn review5_1_a_backfill_with_an_older_card_writes_the_live_title() {
    let mut w = World::new();
    let t = w.thread("t", "old egret title", None);
    w.say(&t, "hello", None);
    w.close();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(w.dir.path().join(format!("{}{suffix}", super::FILE_NAME)));
    }
    let index = w.open();
    index.catch_up(&**w.store().inner()).unwrap();
    // The queue took the card, then a rename landed whose index write failed (written past the
    // index), then the backfill read the log.
    let stale = w.store().card(&t).unwrap();
    w.store()
        .inner()
        .append(&t, vec![title("new heron title")])
        .unwrap();
    let head = w.store().last_seq(&t).unwrap();
    let lines = w.store().inner().read_after(&t, 0).unwrap();
    index
        .backfill_commit(&**w.store().inner(), &stale, lines, head)
        .unwrap();
    assert_eq!(w.find("heron"), vec!["t".to_owned()]);
    assert!(w.find("egret").is_empty());
}

#[test]
fn review5_1_a_row_whose_card_columns_fell_behind_is_read_again_at_start() {
    let mut w = World::new();
    let t = w.thread("t", "fresh grebe title", None);
    w.say(&t, "hello", None);
    // The card columns lag (an old title, an older meta_seq) while the messages are current.
    let path = w.index().path().to_owned();
    w.close();
    {
        let raw = rusqlite::Connection::open(&path).unwrap();
        raw.execute(
            "UPDATE threads SET title = 'stale loon title', meta_seq = meta_seq - 1",
            [],
        )
        .unwrap();
    }
    let index = w.open();
    assert_eq!(w.find("loon"), vec!["t".to_owned()]);
    let report = index.catch_up(&**w.store().inner()).unwrap();
    assert_eq!(report.read, 1);
    assert!(w.find("loon").is_empty());
    assert_eq!(w.find("grebe"), vec!["t".to_owned()]);
}

// ---- final review (round 6) P2s on a9776ef247 ----

#[test]
fn review6_1_a_title_with_a_curly_apostrophe_is_found_by_its_exact_words() {
    let w = World::new();
    w.thread("t", "Julius’s project", None);
    assert_eq!(w.find("Julius’s"), vec!["t".to_owned()]);
    assert_eq!(w.find("julius's project"), vec!["t".to_owned()]);
    let hit = w.search(SearchRequest {
        query: "Julius’s".into(),
        limit: 50,
        ..SearchRequest::default()
    });
    assert_eq!(
        hit[0].snippet, "Julius’s project",
        "the shown title keeps its apostrophe"
    );
}

#[test]
fn review6_2_completeness_comes_from_the_same_snapshot_as_the_rows() {
    let mut w = World::new();
    let t = w.thread("t", "t", None);
    w.say(&t, "a ruddy turnstone", None);
    // The indexer wrote the row before another connection takes the file.
    assert!(w.index().wait_indexed(std::time::Duration::from_secs(10)));
    // Another connection empties the index the way a rebuild's first transaction does, while
    // this index still believes it is complete.
    {
        let raw = rusqlite::Connection::open(w.index().path()).unwrap();
        raw.execute_batch(
            "BEGIN;
             INSERT INTO message_search (message_search) VALUES ('delete-all');
             DELETE FROM messages; DELETE FROM threads;
             UPDATE meta SET value = '0' WHERE key = 'complete';
             COMMIT;",
        )
        .unwrap();
    }
    assert!(
        w.index().is_complete(),
        "the in-memory flag is stale on purpose"
    );
    let result = w
        .index()
        .search(&SearchRequest {
            query: "turnstone".into(),
            ..SearchRequest::default()
        })
        .unwrap();
    assert!(result.matches.is_empty());
    assert!(
        !result.index_complete,
        "empty rows must not be reported complete"
    );
    assert!(result.progress.is_some());
}

/// A store that stamps every card with `card_at` and every line with `line_at` of its thread, so
/// a test chooses which writes tie.
struct Frozen {
    inner: Arc<dyn ThreadStore>,
    line_at: fn(&ThreadId) -> &'static str,
    card_at: fn(&ThreadId) -> &'static str,
}

const FROZEN_AT: &str = "2026-11-30T00:00:00.000Z";

impl Frozen {
    fn card(&self, mut card: ThreadCard) -> ThreadCard {
        card.updated_at = (self.card_at)(&card.id).into();
        card
    }

    fn appended(&self, id: &ThreadId, mut appended: Appended) -> Appended {
        appended.lines = frozen_lines((self.line_at)(id), appended.lines);
        appended.card = self.card(appended.card);
        appended
    }
}

fn frozen_lines(at: &str, mut lines: Vec<LogLine>) -> Vec<LogLine> {
    for line in &mut lines {
        line.at = at.into();
    }
    lines
}

impl ThreadStore for Frozen {
    fn index_epoch(&self) -> Epoch {
        self.inner.index_epoch()
    }
    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        self.inner.create(id, created).map(|a| self.appended(id, a))
    }
    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        self.inner.append(id, events).map(|a| self.appended(id, a))
    }
    fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
        self.inner.card(id).map(|c| Frozen::card(self, c))
    }
    fn fold(&self, id: &ThreadId) -> Option<Fold> {
        self.inner.fold(id)
    }
    fn cards(&self) -> Vec<ThreadCard> {
        self.inner
            .cards()
            .into_iter()
            .map(|c| Frozen::card(self, c))
            .collect()
    }
    fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter {
        let mut cards = self.inner.cards_after(after);
        cards.cards = cards
            .cards
            .into_iter()
            .map(|c| Frozen::card(self, c))
            .collect();
        cards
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
        let at = (self.line_at)(id);
        self.inner
            .read_after(id, after)
            .map(|l| frozen_lines(at, l))
    }
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        let (lines, more) = self.inner.read_page(id, before, limit)?;
        Ok((frozen_lines((self.line_at)(id), lines), more))
    }
    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        self.inner.read_blob(id, blob)
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<goat2_contracts::RunId>> {
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> StoreResult<()> {
        self.inner.flush()
    }
}

#[test]
fn threads_and_messages_written_in_the_same_millisecond_keep_their_written_order() {
    let w = World::new();
    let frozen: Arc<dyn ThreadStore> = Arc::new(Frozen {
        inner: w.store().inner().clone(),
        line_at: |_| FROZEN_AT,
        card_at: |_| FROZEN_AT,
    });
    let store = SearchingStore::new(frozen.clone(), w.index().clone());
    // Written in an order that neither the ids nor their reverse give.
    for (n, id) in ["b", "d", "a", "c"].into_iter().enumerate() {
        let t = ThreadId::from(id);
        store.create(&t, created(id, None)).unwrap();
        let (inp, run) = (format!("in{n}"), format!("r{n}"));
        store
            .append(
                &t,
                vec![
                    input(&inp, "a sanderling flock"),
                    run_started(&run, &[&inp]),
                    run_finished(&run),
                ],
            )
            .unwrap();
    }
    let newest_first = vec!["c", "a", "d", "b"];
    for _ in 0..3 {
        assert_eq!(w.find("sanderling"), newest_first, "live appends");
    }
    // The backfill writes the same ties in the same order, rowids included.
    w.index().rebuild(&*frozen).unwrap();
    for _ in 0..3 {
        assert_eq!(w.find("sanderling"), newest_first, "after a rebuild");
    }
    let rowids: Vec<i64> = ["b", "d", "a", "c"]
        .iter()
        .map(|id| w.index().rowids(id)[0])
        .collect();
    assert!(rowids.windows(2).all(|p| p[0] < p[1]), "{rowids:?}");
}

#[test]
fn rowids_keep_message_time_inside_a_millisecond_when_the_backfill_reads_the_older_thread_first() {
    // pen-linux, review_3 flake: the old thread's last message and the new thread's message fell
    // in one millisecond (.504070028 and .504969591); the old thread, renamed last, is backfilled
    // first.
    let w = World::new();
    let frozen: Arc<dyn ThreadStore> = Arc::new(Frozen {
        inner: w.store().inner().clone(),
        line_at: |id| {
            if id.as_str() == "old" {
                "2026-11-30T07:42:04.504070028Z"
            } else {
                "2026-11-30T07:42:04.504969591Z"
            }
        },
        card_at: |_| FROZEN_AT,
    });
    let store = SearchingStore::new(frozen.clone(), w.index().clone());
    for (n, id) in ["old", "new"].into_iter().enumerate() {
        let t = ThreadId::from(id);
        store.create(&t, created(id, None)).unwrap();
        let (inp, run) = (format!("in{n}"), format!("r{n}"));
        store
            .append(
                &t,
                vec![
                    input(&inp, "a turnstone note"),
                    run_started(&run, &[&inp]),
                    run_finished(&run),
                ],
            )
            .unwrap();
    }
    store
        .append(&ThreadId::from("old"), vec![title("old renamed")])
        .unwrap();
    w.index().rebuild(&*frozen).unwrap();
    let times = w.index().times_in_rowid_order();
    let mut sorted = times.clone();
    sorted.sort();
    assert_eq!(times, sorted, "rowid order is message time order");
}

#[test]
fn threads_updated_within_one_millisecond_order_by_the_later_update_not_the_card_seq() {
    // pen-linux, review_3 flake: a reopened store numbers its cards again (oldest first), so the
    // card seq of a thread renamed last can be lower; within one millisecond the later update
    // still comes first.
    let w = World::new();
    let frozen: Arc<dyn ThreadStore> = Arc::new(Frozen {
        inner: w.store().inner().clone(),
        line_at: |_| FROZEN_AT,
        card_at: |id| {
            if id.as_str() == "old" {
                "2026-11-30T07:42:04.504969591Z"
            } else {
                "2026-11-30T07:42:04.504070028Z"
            }
        },
    });
    let store = SearchingStore::new(frozen.clone(), w.index().clone());
    // "new" is written last, so it holds the higher card seq; "old" was updated later.
    for id in ["old", "new"] {
        store
            .create(
                &ThreadId::from(id),
                created(&format!("whimbrel {id}"), None),
            )
            .unwrap();
    }
    assert_eq!(w.find("whimbrel"), vec!["old", "new"], "search");
    w.index().rebuild(&*frozen).unwrap();
    assert_eq!(w.find("whimbrel"), vec!["old", "new"], "after a rebuild");
    let counting = Counting::new(frozen.clone());
    w.index().rebuild(&counting).unwrap();
    assert_eq!(
        counting.order(),
        vec!["old".to_owned(), "new".to_owned()],
        "backfill order"
    );
}

/// An answer whose message id is fixed (ACP sets it from the item id, which can repeat).
fn answer_as(thread: &ThreadId, run: &str, message: &str, text: &str) -> LogEvent {
    let mut event = answer(thread, run, text);
    if let LogEvent::ItemCompleted(done) = &mut event
        && let goat2_contracts::TurnItemBody::AssistantMessage { message_id, .. } =
            &mut done.item.body
    {
        *message_id = goat2_contracts::MessageId::new(message.to_owned());
    }
    event
}

#[test]
fn an_answer_id_reused_by_a_later_run_keeps_both_answers_live_and_after_a_backfill() {
    // Lane E: ACP item ids restart with the agent, so a later run can finish a message with an
    // id an earlier run already used (Jun's Dev thread: 16 of 165 ids reused by 2-7 runs).
    let w = World::new();
    let t = w.thread("t", "t", None);
    for (n, text) in [
        (1, "the first stonechat answer"),
        (2, "the second wheatear answer"),
    ] {
        let (inp, run) = (format!("in{n}"), format!("r{n}"));
        w.store()
            .append(
                &t,
                vec![
                    input(&inp, "ask again"),
                    run_started(&run, &[&inp]),
                    answer_as(&t, &run, "msg-reused", text),
                    run_finished(&run),
                ],
            )
            .unwrap();
    }
    assert_eq!(w.find("stonechat"), vec!["t".to_owned()], "live, first run");
    assert_eq!(w.find("wheatear"), vec!["t".to_owned()], "live, second run");
    w.index().rebuild(&**w.store().inner()).unwrap();
    assert_eq!(
        w.find("stonechat"),
        vec!["t".to_owned()],
        "backfill, first run"
    );
    assert_eq!(
        w.find("wheatear"),
        vec!["t".to_owned()],
        "backfill, second run"
    );
}
/// Tool output kept in a blob (owner 2026-12-01) is never indexed: only messages are, so a tool
/// item's blob is not even read (it points nowhere here).
#[test]
fn kept_tool_output_is_not_indexed_or_read() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let thread = ThreadId::from("t");
    for body in [
        serde_json::json!({"type": "command_execution", "input": "ls", "outputOmitted": true}),
        serde_json::json!({"type": "dynamic_tool", "toolName": "t", "input": {}, "outputOmitted": true}),
    ] {
        let mut item =
            crate::engine::fake::assistant_item(&thread, &ItemId::from("tool"), "t", "x");
        item.body = serde_json::from_value(body).unwrap();
        let line = LogLine::new(
            3,
            "2026-12-01T00:00:00Z",
            LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id: RunId::from("r"),
                item,
                engine_locator: None,
                blob: Some(BlobRef {
                    path: "blobs/missing-tool-output.txt".into(),
                    size_bytes: 10,
                }),
                full_item: None,
            })),
        );
        let ops = super::ops_of(&store, &thread, &line, &HashMap::new()).unwrap();
        assert!(ops.is_empty());
    }
}

#[test]
fn search_index_enables_incremental_auto_vacuum_and_checkpoints_wal() {
    let w = World::new();
    let raw = rusqlite::Connection::open(w.index().path()).unwrap();
    let auto_vacuum: i64 = raw
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    assert_eq!(
        auto_vacuum, 2,
        "expected search.sqlite auto_vacuum = INCREMENTAL (2)"
    );
    drop(raw);

    // Verify wal_autocheckpoint on the live write connection too.
    {
        let conn = super::lock(&w.index().write);
        let autocheckpoint: i64 = conn
            .pragma_query_value(None, "wal_autocheckpoint", |r| r.get(0))
            .unwrap();
        assert_eq!(
            autocheckpoint,
            super::SQLITE_WAL_AUTOCHECKPOINT_PAGES as i64
        );
    }

    let payload = format!("search hygiene token {}", "z".repeat(8192));
    for i in 0..32 {
        let id = ThreadId::from(format!("t-{i}"));
        w.store()
            .create(&id, created(&format!("Title {i}"), None))
            .unwrap();
        let inp = format!("in-{i}");
        let run = format!("r-{i}");
        w.store()
            .append(
                &id,
                vec![
                    input(&inp, &payload),
                    run_started(&run, &[&inp]),
                    run_finished(&run),
                ],
            )
            .unwrap();
    }
    for i in 0..24 {
        let id = ThreadId::from(format!("t-{i}"));
        w.store().delete(&id).unwrap();
    }
    assert!(w.index().wait_indexed(std::time::Duration::from_secs(10)));

    let freelist_before: i64 = {
        let conn = super::lock(&w.index().write);
        conn.pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap()
    };
    assert!(
        freelist_before > 20,
        "expected > 20 freelist pages before vacuum, got {freelist_before}"
    );

    w.index().maintain(true);

    let freelist_after: i64 = {
        let conn = super::lock(&w.index().write);
        conn.pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap()
    };
    assert!(
        freelist_before - freelist_after >= 20,
        "expected incremental_vacuum to free >= 20 pages in one pass (before={freelist_before}, after={freelist_after})"
    );

    let mut wal_name = w.index().path().as_os_str().to_owned();
    wal_name.push("-wal");
    let wal_path = std::path::PathBuf::from(wal_name);
    if wal_path.exists() {
        assert_eq!(
            std::fs::metadata(&wal_path).unwrap().len(),
            0,
            "expected search.sqlite-wal to be truncated to 0 bytes after maintenance"
        );
    }
    assert_eq!(w.find("hygiene").len(), 8);
}

#[test]
fn search_index_migrates_legacy_auto_vacuum_none_to_incremental() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(super::FILE_NAME);
    {
        let legacy = rusqlite::Connection::open(&path).unwrap();
        legacy.pragma_update(None, "journal_mode", "WAL").unwrap();
        legacy.execute_batch(super::SCHEMA).unwrap();
        legacy
            .execute(
                "INSERT INTO meta (key, value) VALUES ('schema', ?1), ('complete', '1')",
                [super::SCHEMA_VERSION],
            )
            .unwrap();
        let mode: i64 = legacy
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 0);
    }

    // Opening a legacy DB must NOT block startup running VACUUM synchronously.
    let idx = SearchIndex::open(dir.path()).unwrap();
    assert!(idx.needs_auto_vacuum_migration());
    {
        let conn = super::lock(&idx.write);
        let mode: i64 = conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 0, "SearchIndex::open must not block on VACUUM");
    }

    // Background migration upgrades auto_vacuum to INCREMENTAL (2) and records attempt marker.
    idx.migrate_auto_vacuum_if_needed();
    assert!(!idx.needs_auto_vacuum_migration());
    {
        let conn = super::lock(&idx.write);
        let mode: i64 = conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(
            mode, 2,
            "legacy search.sqlite should migrate to INCREMENTAL (2)"
        );
        let marker: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'auto_vacuum_migration_attempted'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(marker, "1");
    }

    // Reopening sees auto_vacuum == 2 and requires no further migration.
    drop(idx);
    let reopened = SearchIndex::open(dir.path()).unwrap();
    assert!(!reopened.needs_auto_vacuum_migration());
}

/// mark_read asks for the newest cardSeq under the host command lock: the search wrapper must answer
/// from its store's own fast path, never the trait fallback that copies and sorts every card.
#[test]
fn the_search_wrapper_forwards_card_head_without_reading_cards() {
    let dir = tempfile::tempdir().unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    let store = SearchingStore::new(Arc::new(NoReads::default()), index);
    assert_eq!(store.card_head(), 41);
}

/// Host status, the expiry pass and the push badge ask these on a timer or a wake: the wrapper must
/// answer from its store's own way, never the trait fallback that copies every card.
#[test]
fn the_search_wrapper_forwards_card_questions_without_copying_the_cards() {
    let dir = tempfile::tempdir().unwrap();
    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let counting = Arc::new(Counting::new(Arc::new(lane)));
    let index = SearchIndex::open(dir.path()).unwrap();
    let store = SearchingStore::new(counting.clone(), index);
    for id in ["a", "b", "c"] {
        store
            .create(&ThreadId::from(id), created(id, None))
            .unwrap();
    }
    counting.card_lists.store(0, Ordering::SeqCst);
    assert!(store.any_card(&mut |card| card.id.as_str() == "b"));
    assert!(!store.any_card(&mut |_| false));
    let found = store.cards_where(&mut |card| card.id.as_str() != "b");
    let ids: Vec<&str> = found.iter().map(|card| card.id.as_str()).collect();
    assert_eq!(ids, ["a", "c"]);
    assert_eq!(store.local_open_asks_count(), 0);
    assert_eq!(counting.card_lists.load(Ordering::SeqCst), 0);
}

/// The host's approval gates keep what they read of a log only for one incarnation of the thread
/// (goat2-host-core gate_log.rs); the production store wraps lane A in this wrapper, which must
/// report it, or every gated call falls back to reading the whole log.
#[test]
fn the_wrapper_reports_the_thread_incarnation() {
    let dir = tempfile::tempdir().unwrap();
    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let inner: Arc<dyn ThreadStore> = Arc::new(lane);
    let index = SearchIndex::open(dir.path()).unwrap();
    let store = SearchingStore::new(inner.clone(), index);
    let id = ThreadId::from("incarnation-thread");
    store.create(&id, created("first", None)).unwrap();
    let first = store.thread_incarnation(&id);
    assert!(first.is_some());
    assert_eq!(first, inner.thread_incarnation(&id));
    store.delete(&id).unwrap();
    assert_eq!(store.thread_incarnation(&id), None);
    store.create(&id, created("again", None)).unwrap();
    let again = store.thread_incarnation(&id);
    assert!(again.is_some() && again != first);
}

/// Bytes of pair terms kept in `messages` beside the ones `pair_search` indexes.
fn stored_pair_text(index: &SearchIndex) -> i64 {
    index
        .write
        .lock()
        .unwrap()
        .query_row(
            "SELECT coalesce(sum(length(CAST(cjk_bigrams AS BLOB))), 0) FROM messages",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

/// The pair index is the only copy of the pair terms: a second one in `messages` was 60 MB of a
/// 470 MB index. Two-character searches, edits of the index and deletes work as before.
#[test]
fn pair_terms_are_not_stored_a_second_time() {
    let mut w = World::new();
    let id = w.thread("pairs", "neutral", None);
    w.say(&id, "검색 기능 배포", None);
    let other = w.thread("other", "neutral", None);
    w.say(&other, "배포 only", None);
    assert_eq!(w.find("검색"), vec!["pairs"]);
    w.close();
    let index = w.open();
    assert_eq!(stored_pair_text(&index), 0);
    index.rebuild(&**w.store().inner()).unwrap();
    assert_eq!(stored_pair_text(&index), 0, "a rebuild stores none either");
    drop(index);
    assert_eq!(w.find("검색"), vec!["pairs"]);
    w.store().delete(&id).unwrap();
    assert!(w.find("검색").is_empty());
    assert_eq!(w.find("배포"), vec!["other"]);
}

/// An index an earlier build wrote: every CJK row holds its terms in `messages` too. The background
/// pass clears them, the pages that held only them go back to the file system (space inside a page that
/// also holds a message stays until a full VACUUM), and every search answers as before.
#[test]
fn the_background_pass_clears_pair_text_of_an_earlier_build() {
    let mut w = World::new();
    let id = w.thread("legacy", "neutral", None);
    for n in 0..600 {
        w.say(&id, &format!("검색 기능 배포 확인 {n}"), None);
    }
    assert_eq!(w.find("검색"), vec!["legacy"]);
    w.close();
    let path = w.dir.path().join("search.sqlite");
    let size = |path: &std::path::Path| std::fs::metadata(path).unwrap().len();
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(super::DROP_PAIR_TRIGGER_SQL).unwrap();
        conn.execute(
            "UPDATE messages SET cjk_bigrams = ?1 WHERE cjk_bigrams IS NOT NULL",
            ["k0123456789abcdef ".repeat(600)],
        )
        .unwrap();
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .unwrap();
    }
    let before = size(&path);
    let index = w.open();
    assert!(stored_pair_text(&index) > 1_000_000);
    let store: Arc<dyn ThreadStore> = w.store().inner().clone();
    index.start_backfill(
        Arc::downgrade(&store),
        Arc::new(super::backfill::NoPressure),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while index.pair_text_pending() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!index.pair_text_pending());
    // Wait for the vacuum that follows, then for the worker itself.
    while index.vacuum_step().unwrap() {}
    index.stop_backfill();
    assert_eq!(stored_pair_text(&index), 0);
    drop(index);
    let after = size(&path);
    assert!(after < before / 2, "{before} -> {after}");
    assert_eq!(w.find("검색"), vec!["legacy"]);
    assert_eq!(w.find("배포"), vec!["legacy"]);
    w.store().delete(&id).unwrap();
    assert!(w.find("검색").is_empty());
}

#[test]
fn cjk_pair_migration_resumes_and_preserves_writes_and_rebuild() {
    let mut w = World::new();
    let id = w.thread("migration", "neutral", None);
    w.say(&id, "검색 first", None);
    w.say(&id, "部署 second", None);
    w.say(&id, "かな third", None);
    assert_eq!(w.find("검색"), vec!["migration"]);
    w.close();
    {
        let conn = rusqlite::Connection::open(w.dir.path().join("search.sqlite")).unwrap();
        conn.execute_batch("DROP TRIGGER IF EXISTS messages_pair_ai; DROP TRIGGER IF EXISTS messages_pair_ad; DROP TRIGGER IF EXISTS messages_pair_au_del; DROP TRIGGER IF EXISTS messages_pair_au_ins; DROP TABLE pair_search; DELETE FROM meta WHERE key IN ('pairs_complete', 'pairs_cursor'); UPDATE meta SET value = '5' WHERE key = 'schema';").unwrap();
        conn.execute("INSERT INTO messages(rowid, thread_id, message_id, role, created_at, text, indexed) VALUES (?1, 'migration', 'pending', 'user', '2026-01-01T00:00:00Z', 'pending text', 0)", [i64::MIN + 1]).unwrap();
    }
    let index = w.open();
    assert!(!index.status().0);
    assert_eq!(
        index
            .write
            .lock()
            .unwrap()
            .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        super::SCHEMA_VERSION
    );
    assert!(!index.migrate_pairs_batch(1).unwrap());
    assert_eq!(
        index
            .write
            .lock()
            .unwrap()
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'pairs_cursor'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        i64::MIN + 1
    );
    drop(index);
    w.say(&id, "한글 live A中 É中", None);
    assert_eq!(w.find("a中"), vec!["migration"]);
    assert_eq!(w.find("e中"), vec!["migration"]);
    assert_eq!(w.find("한글"), vec!["migration"]);
    w.close();
    let index = w.open();
    assert!(!index.status().0);
    while !index.migrate_pairs_batch(1).unwrap() {}
    assert!(index.status().0);
    for term in ["검색", "部署", "かな", "한글"] {
        assert_eq!(w.find(term), vec!["migration"], "{term}");
    }
    index.rebuild(&**w.store().inner()).unwrap();
    for term in ["검색", "部署", "かな", "한글"] {
        assert_eq!(w.find(term), vec!["migration"], "{term}");
    }
    w.store().delete(&id).unwrap();
    assert!(w.find("검색").is_empty());
}

#[test]
fn cjk_upgrade_migrates_cached_messages_when_thread_backfill_stalls() {
    let mut w = World::new();
    let old = w.thread("cached", "neutral", None);
    w.say(&old, "검색 cached", None);
    assert_eq!(w.find("검색"), vec!["cached"]);
    let inner = w.store().inner().clone();
    let missing = ThreadId::from("unreadable");
    inner.create(&missing, created("unreadable", None)).unwrap();
    w.close();
    {
        let conn = rusqlite::Connection::open(w.dir.path().join("search.sqlite")).unwrap();
        conn.execute_batch("DROP TRIGGER IF EXISTS messages_pair_ai; DROP TRIGGER IF EXISTS messages_pair_ad; DROP TRIGGER IF EXISTS messages_pair_au_del; DROP TRIGGER IF EXISTS messages_pair_au_ins; DROP TABLE pair_search; UPDATE meta SET value='5' WHERE key='schema'; UPDATE meta SET value='0' WHERE key='complete';").unwrap();
    }
    let index = SearchIndex::open(w.dir.path()).unwrap();
    let counting = Arc::new(Counting::new(inner));
    *counting.fail_card.lock().unwrap() = Some("unreadable".into());
    let store: Arc<dyn ThreadStore> = counting;
    index.start_backfill(
        Arc::downgrade(&store),
        Arc::new(super::backfill::NoPressure),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !index.pairs_complete() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(index.pairs_complete());
    let result = index
        .search(&SearchRequest {
            query: "검색".into(),
            limit: 50,
            ..SearchRequest::default()
        })
        .unwrap();
    assert!(!result.index_complete);
    assert_eq!(result.total, 1);
    assert_eq!(result.matches[0].thread_id.as_str(), "cached");
    index.stop_backfill();
}

#[test]
fn adversarial_large_query_is_bounded_and_does_not_fail_sqlite() {
    let mut w = World::new();
    let id = w.thread("needle-thread", "word0000 word0001 needle", None);
    w.say(&id, "word0000 word0001 word0002 needle body", None);

    // 1. Adversarial query with 1,500 distinct tokens (> SQLITE_MAX_EXPR_DEPTH=1000).
    let huge_words: String = (0..1500)
        .map(|i| format!("word{i:04}"))
        .collect::<Vec<_>>()
        .join(" ");
    let tokens = rules::message_search_tokens(&huge_words);
    assert!(
        tokens.words.len() <= 32 && tokens.long.len() <= 32 && tokens.short.len() <= 32,
        "expected bounded tokens, got words={} long={} short={}",
        tokens.words.len(),
        tokens.long.len(),
        tokens.short.len()
    );
    let res = w.index().search(&SearchRequest {
        query: huge_words,
        limit: 50,
        ..SearchRequest::default()
    });
    assert!(
        res.is_ok(),
        "adversarial large query must not fail SQLite: {res:?}"
    );

    // 2. Adversarial query with many distinct short non-ASCII tokens (each expands to multiple spellings).
    let non_ascii_short: String = format!(
        "needle {}",
        (0..400)
            .map(|i| format!("é{}", (b'a' + (i % 26) as u8) as char))
            .chain((0..400).map(|i| format!("à{}", (b'0' + (i % 10) as u8) as char)))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let res2 = w.index().search(&SearchRequest {
        query: non_ascii_short,
        limit: 50,
        ..SearchRequest::default()
    });
    assert!(
        res2.is_ok(),
        "non-ASCII short-token query must not fail SQLite: {res2:?}"
    );

    // 3. Adversarial multi-kilobyte short-only query (takes short_title_matches branch).
    let huge_short_only = "a ".repeat(4000);
    let res3 = w.index().search(&SearchRequest {
        query: huge_short_only,
        limit: 50,
        ..SearchRequest::default()
    });
    assert!(res3.is_ok(), "huge short-only query failed: {res3:?}");

    // 4. UTF-8 multibyte boundary safety at MAX_QUERY_BYTES.
    let multibyte = "한글".repeat(400); // 2400 bytes, 3 bytes per char
    let bounded = rules::bound_query(&multibyte);
    assert!(bounded.len() <= rules::MAX_QUERY_BYTES);
    assert!(bounded.is_char_boundary(bounded.len()));

    // 5. Deduplication keeps unique terms bounded while normal queries still match.
    let repeated = format!("{} needle", "word0000 ".repeat(100));
    let rep_tokens = rules::message_search_tokens(&repeated);
    assert_eq!(rep_tokens.long, vec!["word0000", "needle"]);
    assert_eq!(rep_tokens.words.len(), rules::MAX_QUERY_TOKENS);
}

#[test]
fn search_query_deadline_interrupts_and_leaves_read_conn_clean() {
    let mut w = World::new();
    for i in 0..20 {
        let id = w.thread(&format!("thr-{i}"), &format!("deadline test {i}"), None);
        w.say(&id, &format!("searchable deadline body item {i}"), None);
    }

    let req = SearchRequest {
        query: "searchable deadline".into(),
        limit: 50,
        ..SearchRequest::default()
    };
    let interrupted = w
        .index()
        .search_with_budget(&req, std::time::Duration::ZERO, 1);
    assert!(
        matches!(
            interrupted,
            Err(super::SearchError::Sql(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error {
                    code: rusqlite::ErrorCode::OperationInterrupted,
                    ..
                },
                _
            )))
        ),
        "expected OperationInterrupted on expired deadline, got: {interrupted:?}"
    );

    // Subsequent normal search must succeed immediately (progress handler cleared & snapshot rolled back).
    let ok = w.index().search(&req).unwrap();
    assert_eq!(ok.total, 20);
}
/// Both connections keep sorts in memory, on a new file and on a reopened one (the settings are
/// per connection). The memory map and cell checks are covered in `substring_tests`.
#[test]
fn both_connections_use_memory_temp_store() {
    let dir = tempfile::tempdir().unwrap();
    for _ in 0..2 {
        let index = SearchIndex::open(dir.path()).unwrap();
        for conn in [index.write.lock().unwrap(), index.read.lock().unwrap()] {
            let temp_store: i64 = conn
                .query_row("PRAGMA temp_store", [], |r| r.get(0))
                .unwrap();
            assert_eq!(temp_store, 2, "temp_store = MEMORY");
        }
    }
}

fn fragmented_search_index() -> World {
    let mut w = World::new();
    // Keep the small transactions separate until maintenance gets a chance to merge.
    super::lock(&w.index().write)
        .execute_batch(
            "INSERT INTO message_search(message_search,rank) VALUES('automerge',0),('crisismerge',64);
             INSERT INTO pair_search(pair_search,rank) VALUES('automerge',0),('crisismerge',64);",
        )
        .unwrap();
    for i in 0..12 {
        let id = w.thread(&format!("compact-{i}"), "storage", None);
        for j in 0..4 {
            w.say(
                &id,
                &format!("{i}-{j} 검색 기능을 고쳐 주세요 prefixNeedleSuffix résumé"),
                None,
            );
        }
    }
    assert!(w.index().wait_indexed(std::time::Duration::from_secs(10)));
    w
}

fn search_segments(index: &SearchIndex) -> (u32, u32) {
    super::lock(&index.write)
        .query_row(
            "SELECT (SELECT count(DISTINCT segid) FROM message_search_idx),
                    (SELECT count(DISTINCT segid) FROM pair_search_idx)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

#[test]
fn maintenance_merges_eligible_segments_in_both_indexes() {
    let w = fragmented_search_index();
    let before = search_segments(w.index());
    assert!(before.0 >= 4 && before.1 >= 4, "{before:?}");
    w.index().maintain(true);
    let after = search_segments(w.index());
    assert!(
        after.0 < before.0 && after.1 < before.1,
        "{before:?} -> {after:?}"
    );
}

#[test]
fn storage_compaction_preserves_hits_and_reclaims_space() {
    let w = fragmented_search_index();
    let index = w.index();
    let results = || {
        ["검색", "기능을", "fixneed", "resume"].map(|query| {
            let hits = w.search(SearchRequest {
                query: query.into(),
                hits_per_thread: 4,
                limit: 50,
                ..Default::default()
            });
            assert_eq!(hits.len(), 48, "{query}");
            hits
        })
    };
    let hits = results();
    let before = search_segments(index);
    assert!(before.0 > 1 && before.1 > 1);
    let size = || {
        let path = index.path();
        let db = std::fs::metadata(path).unwrap().len();
        let wal = std::fs::metadata(path.with_extension("sqlite-wal"))
            .unwrap()
            .len();
        (db, wal)
    };
    super::lock(&index.write)
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            row.get::<_, i64>(0)
        })
        .map(|busy| assert_eq!(busy, 0))
        .unwrap();
    let (db, wal) = size();
    let report = index
        .compact_storage(std::time::Duration::from_secs(10))
        .unwrap();
    assert!(report.finished && !report.budget_exhausted, "{report:?}");
    assert_eq!(search_segments(index), (1, 1));
    assert_eq!(report.bytes_before, db + wal);
    assert_eq!(report.freelist_pages_after, 0);
    let (after, wal) = size();
    assert_eq!(wal, 0);
    assert_eq!(report.bytes_after, after);
    assert!(after <= db, "{report:?}");
    assert_eq!(hits, results());
    assert_eq!(serde_json::to_value(report).unwrap()["bytesAfter"], after);
}

#[test]
fn storage_compaction_tiny_budget_leaves_writer_and_index_usable() {
    let mut w = fragmented_search_index();
    let before = search_segments(w.index());
    let report = w
        .index()
        .compact_storage(std::time::Duration::from_nanos(1))
        .unwrap();
    assert!(report.budget_exhausted && !report.finished, "{report:?}");
    assert_eq!(report.bytes_before, report.bytes_after);
    assert_eq!(before, search_segments(w.index()));
    let id = w.thread("later", "more", None);
    w.say(&id, "still searchable afterwards", None);
    assert_eq!(w.find("afterwards"), ["later"]);
}

#[test]
fn storage_compaction_keeps_wal_snapshot_readable_and_defers_truncation() {
    let w = fragmented_search_index();
    let index = w.index();
    let reader = super::lock(&index.read);
    let snapshot = reader.unchecked_transaction().unwrap();
    let count = || {
        snapshot
            .query_row(
                "SELECT count(*) FROM message_search WHERE message_search MATCH 'needle'",
                [],
                |r| r.get::<_, u32>(0),
            )
            .unwrap()
    };
    assert_eq!(count(), 48);
    let report = std::thread::scope(|scope| {
        scope
            .spawn(|| index.compact_storage(std::time::Duration::from_secs(2)))
            .join()
            .unwrap()
            .unwrap()
    });
    assert!(
        !report.wal_truncated && !report.budget_exhausted,
        "{report:?}"
    );
    assert_eq!(search_segments(index), (1, 1));
    assert_eq!(count(), 48);
    drop(snapshot);
    drop(reader);
    assert!(
        index
            .compact_storage(std::time::Duration::from_secs(2))
            .unwrap()
            .finished
    );
    assert_eq!(w.find("needle").len(), 12);
}

#[test]
fn storage_compaction_respects_busy_writer_and_rejects_overlap() {
    use std::time::Duration;

    let w = fragmented_search_index();
    let index = w.index();
    let (release, holder) = hold_index_write(index.clone());
    let report = index.compact_storage(Duration::from_millis(2)).unwrap();
    assert!(report.budget_exhausted && !report.finished, "{report:?}");
    release.send(()).unwrap();
    holder.join().unwrap();

    // Stop inside the first merge commit. Probing the guard with try_lock from
    // this thread would itself race (and could reject) the first compaction.
    let (entered, ready) = std::sync::mpsc::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    let mut first_commit = true;
    super::lock(&index.write)
        .commit_hook(Some(move || {
            if std::mem::take(&mut first_commit) {
                let _ = entered.send(());
                return wait.recv_timeout(Duration::from_secs(10)).is_err();
            }
            false
        }))
        .unwrap();
    std::thread::scope(|scope| {
        let first = scope.spawn(|| index.compact_storage(Duration::from_secs(10)));
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        let overlap = index.compact_storage(Duration::ZERO);
        resume.send(()).unwrap();
        assert!(matches!(
            overlap,
            Err(super::SearchError::CompactionInProgress)
        ));
        assert!(first.join().unwrap().unwrap().finished);
    });
}

#[test]
fn storage_compaction_respects_legacy_vacuum_migration_and_size_marker() {
    for skipped in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let legacy = rusqlite::Connection::open(dir.path().join(super::FILE_NAME)).unwrap();
        legacy.execute_batch(super::SCHEMA).unwrap();
        if skipped {
            legacy
                .execute(
                    "INSERT INTO meta(key, value) VALUES (?1, 'skipped_size')",
                    [super::META_AUTO_VACUUM_MIGRATION_ATTEMPTED],
                )
                .unwrap();
        }
        drop(legacy);
        let index = SearchIndex::open(dir.path()).unwrap();
        assert_eq!(index.needs_auto_vacuum_migration(), !skipped);
        let report = index
            .compact_storage(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(report.migration_skipped_size, skipped);
        assert_eq!(report.incremental_vacuum_enabled, !skipped);
        assert_eq!(report.finished, !skipped);
        assert!(!report.budget_exhausted);
        assert!(!index.needs_auto_vacuum_migration());
    }
}

#[test]
fn storage_compaction_finishes_partial_idle_merges_and_preserves_long_text() {
    let mut w = World::new();
    super::lock(&w.index().write)
        .execute(
            "INSERT INTO message_search(message_search,rank) VALUES('automerge',0)",
            [],
        )
        .unwrap();
    // Many distinct trigrams force more than one eight-page merge step.
    let text: String = (0..2000).map(|i| format!("token{i:04} ")).collect();
    for i in 0..7 {
        let id = w.thread(&format!("long-{i}"), "long", None);
        w.say(&id, &format!("{text}뒤쪽 검색 tailNeedle"), None);
    }
    assert!(w.index().wait_indexed(std::time::Duration::from_secs(10)));
    let before = w.find("ailneed");
    assert_eq!(before.len(), 7);
    let index = w.index().clone();
    w.close(); // Drive exactly one idle tick without racing the live indexer.
    index.schedule_merges();
    index.merge_if_idle();
    assert!(index.merge_pending[0].load(Ordering::Relaxed));
    assert!(search_segments(&index).0 > 1);
    let report = index
        .compact_storage(std::time::Duration::from_secs(10))
        .unwrap();
    assert!(report.finished, "{report:?}");
    assert_eq!(search_segments(&index), (1, 1));
    index.merge_if_idle();
    assert!(
        index
            .merge_pending
            .iter()
            .all(|flag| !flag.load(Ordering::Relaxed))
    );
    drop(index);
    w.open();
    assert_eq!(w.find("ailneed"), before);
    assert_eq!(w.find("뒤쪽"), before);
}

/// Both connections cap the WAL a checkpoint leaves behind (a backfill burst or an FTS optimize can
/// grow it far past the autocheckpoint size).
#[test]
fn the_search_index_bounds_its_wal_with_journal_size_limit() {
    let dir = tempfile::tempdir().unwrap();
    let idx = SearchIndex::open(dir.path()).unwrap();
    for conn in [super::lock(&idx.write), super::lock(&idx.read)] {
        let limit: i64 = conn
            .pragma_query_value(None, "journal_size_limit", |r| r.get(0))
            .unwrap();
        assert_eq!(limit, 64 * 1024 * 1024);
    }
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(
        dir.path(),
        "search.sqlite",
        |dir| {
            SearchIndex::open(dir).unwrap();
        },
    );
}

#[test]
fn periodic_compaction_respects_idle_interval_busy_and_persists_last_compacted_at() {
    use std::time::Duration;

    let mut w = World::new();
    // Prevent automerge so multiple writes create multiple FTS5 segments.
    super::lock(&w.index().write)
        .execute(
            "INSERT INTO message_search(message_search,rank) VALUES('automerge',0)",
            [],
        )
        .unwrap();
    for i in 0..8 {
        let id = w.thread(&format!("per-{i}"), "periodic", None);
        w.say(
            &id,
            &format!("periodic compact needle {i} alpha beta 뒤쪽 검색"),
            None,
        );
    }
    assert!(w.index().wait_indexed(Duration::from_secs(10)));
    let index = w.index().clone();
    // Mark backfill & pairs complete as a live host does after catch-up.
    index.complete.store(true, Ordering::SeqCst);
    index.pairs_complete.store(true, Ordering::SeqCst);
    w.close();
    assert!(
        search_segments(&index).0 > 1,
        "expected multiple FTS5 segments before periodic compaction"
    );

    // 1. Recent write inside idle_quiet skips compaction cleanly.
    index.note_index_write();
    assert!(
        index
            .maybe_compact_periodically(
                Duration::from_secs(24 * 60 * 60),
                Duration::from_secs(60),
                Duration::from_secs(5),
            )
            .unwrap()
            .is_none()
    );

    // 2. Busy writer lock skips cleanly without blocking.
    {
        let _held = super::lock(&index.write);
        let started = std::time::Instant::now();
        assert!(
            index
                .maybe_compact_periodically(
                    Duration::from_secs(24 * 60 * 60),
                    Duration::ZERO,
                    Duration::from_secs(5),
                )
                .unwrap()
                .is_none()
        );
        assert!(started.elapsed() < Duration::from_millis(200));
    }

    // 3. Tiny budget that cannot finish does NOT prematurely persist last_compacted_at.
    let tiny = index
        .maybe_compact_periodically_with_backoff(
            Duration::from_secs(24 * 60 * 60),
            Duration::ZERO,
            Duration::from_nanos(1),
            Duration::ZERO,
        )
        .unwrap()
        .expect("tiny-budget periodic attempt should run");
    assert!(tiny.budget_exhausted);
    assert!(
        index.last_compacted_at().is_none(),
        "unfinished pass must not set last_compacted_at"
    );

    // 4. Full periodic pass optimizes segments, truncates WAL, and persists last_compacted_at.
    let report = index
        .maybe_compact_periodically_with_backoff(
            Duration::from_secs(24 * 60 * 60),
            Duration::ZERO,
            Duration::from_secs(10),
            Duration::ZERO,
        )
        .unwrap()
        .expect("idle periodic compaction should run");
    assert!(report.finished, "{report:?}");
    assert!(report.wal_truncated, "{report:?}");
    assert_eq!(search_segments(&index), (1, 1));
    let stamped = index
        .last_compacted_at()
        .expect("completed compaction must record last_compacted_at");

    // 5. Rate-limited within interval (same instance).
    assert!(
        index
            .maybe_compact_periodically(
                Duration::from_secs(24 * 60 * 60),
                Duration::ZERO,
                Duration::from_secs(5),
            )
            .unwrap()
            .is_none()
    );

    // 6. Persisted across reopen: a restarted host respects the daily interval.
    drop(index);
    w.open();
    let reopened = w.index().clone();
    reopened.complete.store(true, Ordering::SeqCst);
    reopened.pairs_complete.store(true, Ordering::SeqCst);
    assert_eq!(reopened.last_compacted_at(), Some(stamped));
    assert!(
        reopened
            .maybe_compact_periodically(
                Duration::from_secs(24 * 60 * 60),
                Duration::ZERO,
                Duration::from_secs(5),
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(w.find("periodic compact needle").len(), 8);
}

#[test]
fn search_indexer_parks_with_zero_wakeups_when_idle_and_wakes_on_write_and_merge() {
    use std::time::{Duration, Instant};

    let mut w = World::new();
    let id = w.thread("idle-wakeup-test", "idle wakeup thread", None);
    w.say(&id, "initial message before going idle", None);
    assert!(w.index().wait_indexed(Duration::from_secs(10)));

    // Wait for any initial FTS merge step to clear so the indexer parks indefinitely.
    let settle_deadline = Instant::now() + Duration::from_secs(5);
    while w.index().has_merge_pending() && Instant::now() < settle_deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!w.index().has_merge_pending());
    // Allow one scheduling slice for the indexer thread to enter `wait_while`.
    std::thread::sleep(Duration::from_millis(50));

    let before = w.store().indexer_idle_wakeups_for_test();
    std::thread::sleep(Duration::from_millis(700));
    let after = w.store().indexer_idle_wakeups_for_test();
    assert_eq!(
        before, after,
        "idle search-indexer must not wake on a 200ms timer (before={before}, after={after})"
    );

    // A new write wakes the parked indexer immediately and indexes cleanly.
    let wake_start = Instant::now();
    w.say(&id, "event driven wakeup needle", None);
    assert!(w.index().wait_indexed(Duration::from_secs(5)));
    assert!(
        wake_start.elapsed() < Duration::from_millis(500),
        "write wakeup took {:?}",
        wake_start.elapsed()
    );
    assert_eq!(
        w.find("event driven wakeup needle"),
        vec!["idle-wakeup-test"]
    );

    // External `schedule_merges()` wakes a parked indexer and drains `merge_pending` cleanly.
    w.index().schedule_merges();
    let merge_deadline = Instant::now() + Duration::from_secs(5);
    while w.index().has_merge_pending() && Instant::now() < merge_deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !w.index().has_merge_pending(),
        "external schedule_merges must wake parked indexer and drain pending merges"
    );
}

#[test]
fn legacy_pair_text_scan_uses_partial_covering_index() {
    let dir = tempfile::tempdir().unwrap();
    let idx = SearchIndex::open(dir.path()).unwrap();
    let conn = super::lock(&idx.write);
    let plan: Vec<String> = conn
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT rowid FROM messages
             WHERE rowid > ?1 AND cjk_bigrams IS NOT NULL AND cjk_bigrams <> ''
             ORDER BY rowid LIMIT ?2",
        )
        .unwrap()
        .query_map(rusqlite::params![i64::MIN, 256i64], |r| {
            r.get::<_, String>(3)
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|detail| detail.contains("messages_legacy_pair_text")),
        "expected partial covering index messages_legacy_pair_text in query plan, got {plan:?}"
    );
}

#[test]
fn schema_7_without_cjk_bigrams_column_upgrades_in_place_with_partial_index() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("search.sqlite");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE threads (
               thread_id TEXT PRIMARY KEY,
               project_id TEXT NOT NULL,
               title TEXT NOT NULL,
               created_at INTEGER NOT NULL,
               updated_at INTEGER NOT NULL,
               archived INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE messages (
               rowid INTEGER PRIMARY KEY,
               thread_id TEXT NOT NULL,
               message_id TEXT NOT NULL,
               run_id TEXT NOT NULL DEFAULT '',
               role TEXT NOT NULL,
               created_at INTEGER NOT NULL,
               indexed INTEGER NOT NULL DEFAULT 1,
               UNIQUE (thread_id, message_id, run_id)
             );
             CREATE VIRTUAL TABLE message_search USING fts5(
               text,
               content = '',
               contentless_delete = 1,
               tokenize = 'trigram remove_diacritics 1'
             );
             CREATE VIRTUAL TABLE pair_search USING fts5(
               terms, content = '', contentless_delete = 1
             );
             INSERT INTO meta (key, value) VALUES ('schema', '7'), ('complete', '1');
             INSERT INTO threads (thread_id, project_id, title, created_at, updated_at, archived)
               VALUES ('t-legacy', 'p1', 'Legacy Title', 100, 100, 0);
             INSERT INTO messages (rowid, thread_id, message_id, run_id, role, created_at, indexed)
               VALUES (1, 't-legacy', 'm1', '', 'user', 100, 1);
             INSERT INTO message_search (rowid, text) VALUES (1, 'surviving legacy message');",
        )
        .unwrap();
    }

    let idx = SearchIndex::open(dir.path()).unwrap();
    let conn = super::lock(&idx.write);
    let schema: String = conn
        .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let complete: String = conn
        .query_row("SELECT value FROM meta WHERE key = 'complete'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let msg_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE thread_id = 't-legacy'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(schema, super::SCHEMA_VERSION);
    assert_eq!(
        complete, "1",
        "in-place upgrade must preserve existing index"
    );
    assert_eq!(msg_count, 1, "in-place upgrade must preserve existing rows");

    let plan: Vec<String> = conn
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT rowid FROM messages
             WHERE rowid > ?1 AND cjk_bigrams IS NOT NULL AND cjk_bigrams <> ''
             ORDER BY rowid LIMIT ?2",
        )
        .unwrap()
        .query_map(rusqlite::params![i64::MIN, 256i64], |r| {
            r.get::<_, String>(3)
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|detail| detail.contains("messages_legacy_pair_text")),
        "upgraded DB must create and use messages_legacy_pair_text, got {plan:?}"
    );
}
