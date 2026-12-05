//! WebSocket tests that need the facade, split out of the router's tests when `ws/` moved to
//! goat2-host-ws (PART_HOT Wave 2 W2-ws): the ones that open a whole `Host` (from `ws/mod.rs` and
//! `ws/phone.rs`), the cards catch-up test that raises the open-file limit with
//! `server::require_open_files`, and the two peer tests that bind the control plane's
//! `MachineDrainRegistry` (from `ws/peer_tests.rs`). `ws.rs` declares this file as `ws::tests`, so the
//! moved tests keep their names (`ws::tests::...`, `ws::tests::peer_router::...`); the phone ones are
//! under `ws::tests::phone`.
//!
//! The helpers are copies of the ones in those test modules. `setup` opens its store and goes through
//! `setup_on`, and `setup_served` serves `router_with`: the same as the originals' `setup_with_pause`
//! and `router_paused` with no writer pause, which goat2-host-ws keeps to its own tests.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    CardCursor, EngineConfig, FollowUpMode, ItemId, LogEvent, MachineRef, ThreadChanged,
    ThreadCreated, ThreadId, ThreadKind, TurnItem,
};
use goat2_mesh::remote::RemoteCards;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message as ClientMessage};

use super::*;
use crate::api::{
    BotProfile, CardUpdate, Command, CommandReply, CommandValue, Reason, StreamingItem, ThreadLive,
    WsHost, command_error,
};
use crate::store::{LaneAStore, ThreadStore};

fn test_selection() -> goat2_contracts::ModelSelection {
    goat2_contracts::ModelSelection {
        instance_id: "codex".into(),
        model: "m".into(),
        options: None,
    }
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

type OnWatch = std::sync::Mutex<Option<Box<dyn FnOnce(&Fake) + Send>>>;

struct Fake {
    store: Arc<LaneAStore>,
    cards: broadcast::Sender<CardUpdate>,
    lines: broadcast::Sender<ThreadLive>,
    inject_line: std::sync::atomic::AtomicBool,
    stalled_ms: std::sync::atomic::AtomicU64,
    terminals: Option<Arc<crate::terminal::TerminalService>>,
    cursor: Arc<crate::cursor::CursorHub>,
    /// Calls of [WsHost::cards_caught_up].
    caught_up: std::sync::atomic::AtomicUsize,
    caught_up_signal: tokio::sync::Notify,
    /// The providers list; refresh_providers publishes on it and answers at once.
    providers: tokio::sync::watch::Sender<crate::providers::ProviderList>,
    /// What [WsHost::running_items] answers, in order; [WsHost::item_is_running] checks it.
    running: std::sync::Mutex<Vec<Arc<TurnItem>>>,
    /// Streams [WsHost::live_streams] answers as ended (every other one is live).
    ended_streams: std::sync::Mutex<HashSet<u64>>,
    /// Run once right after [WsHost::watch_thread] subscribes (before the replay reads).
    on_watch: OnWatch,
    /// What [WsHost::remote_cards] answers (R-D).
    remote: std::sync::Mutex<Option<Arc<RemoteCards>>>,
    /// The inbox list; served by [WsHost::watch_inbox] only while `serves_inbox` is set.
    inbox: tokio::sync::watch::Sender<crate::core::inbox_feed::InboxState>,
    serves_inbox: std::sync::atomic::AtomicBool,
    /// This fake host's own overflow trigger (never shared with another test's host).
    overflow: Arc<OverflowTrigger>,
    /// The attention log, its newest sequence and the newest sequence a page returned; served by
    /// [WsHost::watch_attention] only while `serves_attention` is set.
    attention: std::sync::Mutex<Vec<goat2_contracts::ChannelAttentionEvent>>,
    attention_seq: tokio::sync::watch::Sender<u64>,
    attention_served: std::sync::atomic::AtomicU64,
    serves_attention: std::sync::atomic::AtomicBool,
    /// [WsHost::attention_after] fails (an unreadable event store in the real host).
    attention_fails: std::sync::atomic::AtomicBool,
    /// Lost ranges (inclusive) the store recorded, oldest first, as P2-E's store keeps them,
    /// and how many pages were read.
    attention_lost: std::sync::Mutex<Vec<(u64, u64)>>,
    attention_reads: std::sync::atomic::AtomicUsize,
    /// Non-zero: stop_thread answers a thread id of this many bytes starting with
    /// [ANSWER_MARK] (C5-28 frame cap tests); zero: "t".
    answer_bytes: std::sync::atomic::AtomicUsize,
    /// What [WsHost::store] answers instead of `store` while set.
    store_override: std::sync::Mutex<Option<Arc<dyn ThreadStore>>>,
    /// The desktop tab relay (P3-S).
    screen_relay: Arc<crate::screen::relay::TabRelay>,
    /// What [WsHost::search_index] answers (P5-S `search_threads`).
    search: std::sync::Mutex<Option<Arc<crate::search::SearchIndex>>>,
    /// Optional fleet snapshot for `subscribe_fleet` / `subscribe_fleet_summary` tests.
    fleet_snapshot: std::sync::Mutex<Option<Result<goat2_contracts::FleetSnapshot, String>>>,
    host_status_tick: tokio::sync::watch::Sender<u64>,
    /// What [WsHost::read_refreshed_since] answers from: (thread, newest cardSeq at the mark).
    read_refreshed: std::sync::Mutex<Vec<(ThreadId, u64)>>,
}

/// The start of the large answers the fake host gives, so a test can tell content in a log.
const ANSWER_MARK: &str = "ANSWER-CONTENT-";

#[async_trait]
impl WsHost for Fake {
    fn read_refreshed_since(&self, card_seq: u64) -> Vec<ThreadId> {
        self.read_refreshed
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, head)| *head >= card_seq)
            .map(|(id, _)| id.clone())
            .collect()
    }
    fn search_index(&self) -> Option<Arc<crate::search::SearchIndex>> {
        self.search.lock().unwrap().clone()
    }
    fn remote_cards(&self) -> Option<Arc<RemoteCards>> {
        self.remote.lock().unwrap().clone()
    }
    fn overflow_trigger(&self) -> Option<Arc<OverflowTrigger>> {
        Some(self.overflow.clone())
    }
    fn screen_relay(&self) -> Option<Arc<crate::screen::relay::TabRelay>> {
        Some(self.screen_relay.clone())
    }
    fn this_machine(&self) -> Option<MachineRef> {
        serde_json::from_value(json!({"nodeId": "this-host", "name": "This host"})).ok()
    }
    async fn query_usage(&self, _: bool) -> Option<goat2_contracts::UsageLedgerSnapshot> {
        Some(crate::providers::usage_ledger::empty_wire_snapshot())
    }
    fn cards_caught_up(&self) {
        self.caught_up
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.caught_up_signal.notify_one();
    }
    fn watch_cursor(
        &self,
        thread_id: &ThreadId,
    ) -> (
        Vec<goat2_contracts::AgentCursorSnapshot>,
        mpsc::UnboundedReceiver<goat2_contracts::AgentCursorSnapshot>,
    ) {
        self.cursor.subscribe(thread_id)
    }
    fn ui_token(&self) -> String {
        "secret".into()
    }
    fn store(&self) -> Arc<dyn ThreadStore> {
        match self.store_override.lock().unwrap().clone() {
            Some(store) => store,
            None => self.store.clone(),
        }
    }
    fn bots(&self) -> Vec<BotProfile> {
        vec![]
    }
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        self.cards.subscribe()
    }
    fn live_streams(&self, _: &ThreadId, streams: &[u64]) -> HashSet<u64> {
        let ended = self.ended_streams.lock().unwrap();
        streams
            .iter()
            .copied()
            .filter(|s| !ended.contains(s))
            .collect()
    }
    fn watch_thread(&self, _: &ThreadId) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        let rx = self.lines.subscribe();
        let hook = self.on_watch.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(self);
        }
        if self
            .inject_line
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            let line = self
                .store
                .read_after(&ThreadId::from("t"), 0)
                .unwrap()
                .pop()
                .unwrap();
            self.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
        }
        (
            rx,
            vec![StreamingItem {
                item_id: ItemId::from("item"),
                stream: 1,
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                base: 0,
                text: "hello".into(),
            }],
        )
    }
    fn running_items(&self, _: &ThreadId) -> Vec<Arc<TurnItem>> {
        self.running.lock().unwrap().clone()
    }
    fn item_is_running(&self, _: &ThreadId, item: &Arc<TurnItem>) -> bool {
        self.running.lock().unwrap().iter().any(|r| r.id == item.id)
    }
    fn stalled_ms_since(&self, _: Instant) -> u64 {
        self.stalled_ms.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn terminals(&self) -> Option<Arc<crate::terminal::TerminalService>> {
        self.terminals.clone()
    }
    fn watch_providers(&self) -> tokio::sync::watch::Receiver<crate::providers::ProviderList> {
        self.providers.subscribe()
    }
    fn watch_host_status(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        self.fleet_snapshot
            .lock()
            .unwrap()
            .is_some()
            .then(|| self.host_status_tick.subscribe())
    }
    fn fleet(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
        self.fleet_snapshot.lock().unwrap().clone()
    }
    fn watch_inbox(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>> {
        self.serves_inbox
            .load(std::sync::atomic::Ordering::SeqCst)
            .then(|| self.inbox.subscribe())
    }
    fn watch_attention(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        self.serves_attention
            .load(std::sync::atomic::Ordering::SeqCst)
            .then(|| self.attention_seq.subscribe())
    }
    fn attention_after(
        &self,
        sequence: u64,
    ) -> Result<crate::api::AttentionPage, crate::bot::alerts::AlertsError> {
        if self
            .attention_fails
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(crate::bot::alerts::AlertsError::Read);
        }
        // As P2-E's store builds a page (alerts::page_of): the next lost range is the gap when
        // nothing deliverable lies before it; then the kept events after it, up to the
        // following range. Otherwise the kept events up to the next range, gap next time.
        let events = self.attention.lock().unwrap();
        let ranges = self.attention_lost.lock().unwrap();
        self.attention_reads
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let next = ranges.iter().find(|r| r.1 > sequence).copied();
        let gap_next = next.filter(|&(start, _)| {
            start <= sequence + 1
                || !events
                    .iter()
                    .any(|e| e.sequence > sequence && e.sequence < start)
        });
        let (gap, from, until) = match (gap_next, next) {
            (Some((start, end)), _) => {
                let after = ranges.iter().find(|r| r.0 > end).map(|r| r.0);
                (
                    Some(goat2_contracts::AttentionGap {
                        from: start.max(sequence + 1),
                        to: end,
                    }),
                    end,
                    after,
                )
            }
            (None, Some((start, _))) => (None, sequence, Some(start)),
            (None, None) => (None, sequence, None),
        };
        let page: Vec<_> = events
            .iter()
            .filter(|e| e.sequence > from && until.is_none_or(|u| e.sequence < u))
            .take(crate::bot::alerts::PAGE_SIZE)
            .cloned()
            .collect();
        if let Some(last) = page.last() {
            self.attention_served
                .fetch_max(last.sequence, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(crate::api::AttentionPage { gap, events: page })
    }
    async fn command(&self, command: Command) -> CommandReply {
        if matches!(command, Command::RenameThread { .. }) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        match command {
            Command::StopThread { .. } => {
                let bytes = self.answer_bytes.load(std::sync::atomic::Ordering::SeqCst);
                let thread_id = if bytes == 0 {
                    "t".to_owned()
                } else {
                    format!(
                        "{ANSWER_MARK}{}",
                        "x".repeat(bytes.saturating_sub(ANSWER_MARK.len()))
                    )
                };
                Ok(CommandValue {
                    thread_id: Some(ThreadId::new(thread_id)),
                    ..Default::default()
                })
            }
            Command::RefreshProviders { .. } => {
                // Only the first refresh changes the list; later ones find it unchanged
                // and must still put a providers frame before their answer.
                self.providers.send_if_modified(|list| {
                    let first = list.is_none();
                    list.get_or_insert_with(Vec::new);
                    first
                });
                Ok(CommandValue::default())
            }
            _ => Err(command_error(Reason::NotAllowed, "refused")),
        }
    }
}

fn created() -> ThreadCreated {
    ThreadCreated {
        kind: ThreadKind::User,
        title: "test".into(),
        project_id: None,
        bot_id: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        parent: None,
        launched_by: None,
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: test_selection(),
            runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
    }
}

async fn connect(url: &str) -> Socket {
    tokio_tungstenite::connect_async(format!("{url}?token=secret"))
        .await
        .unwrap()
        .0
}

/// [connect] with a 4 KB receive buffer: the socket buffers then hold little of what the host
/// sends a client that stops reading, so a few hundred KB of frames fill the host's queue (a
/// card frame is under 1 KB; autotuned loopback buffers take several MB).
async fn connect_slow_reader(url: &str) -> Socket {
    let addr: std::net::SocketAddr = url
        .trim_start_matches("ws://")
        .trim_end_matches("/ws")
        .parse()
        .unwrap();
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let stream = socket.connect(addr).await.unwrap();
    tokio_tungstenite::client_async(format!("{url}?token=secret"), MaybeTlsStream::Plain(stream))
        .await
        .unwrap()
        .0
}

async fn write(ws: &mut Socket, value: Value) {
    ws.send(ClientMessage::Text(value.to_string().into()))
        .await
        .unwrap();
}

/// The next frame other than the host's heartbeat, which is answered and skipped
/// ([super::test_ping]).
async fn read(ws: &mut Socket) -> Value {
    loop {
        let frame = read_with_pings(ws).await;
        if !test_ping::answered_ping(ws, &frame).await {
            return frame;
        }
    }
}

/// The next frame, pings included, for the tests of the heartbeat itself.
async fn read_with_pings(ws: &mut Socket) -> Value {
    let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}

/// The next frame before `deadline`, else a panic with `stalled()`'s account: one deadline for
/// a whole phase whose time grows with its frames, where read's 2 s per frame would fire while
/// a loaded machine has the host serialize thousands of frames before the first goes out.
/// Pings are answered and skipped as in [read].
async fn read_by(
    ws: &mut Socket,
    deadline: tokio::time::Instant,
    stalled: impl FnOnce() -> String,
) -> Value {
    loop {
        let Ok(msg) = tokio::time::timeout_at(deadline, ws.next()).await else {
            panic!("{}", stalled());
        };
        let msg = msg.unwrap().unwrap();
        let frame: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        if !test_ping::answered_ping(ws, &frame).await {
            return frame;
        }
    }
}

async fn read_until(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
    loop {
        let frame = read(ws).await;
        if want(&frame) {
            return frame;
        }
    }
}

/// A fake host serving thread "t" on a fresh store, as the router tests' `setup()`.
async fn setup() -> (tempfile::TempDir, Arc<Fake>, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    setup_on(dir, store, WsOptions::default()).await
}

/// [setup_with_options] over a store the caller opened in `dir`.
async fn setup_on(
    dir: tempfile::TempDir,
    store: Arc<LaneAStore>,
    options: WsOptions,
) -> (tempfile::TempDir, Arc<Fake>, String) {
    setup_served(dir, store, options).await
}

async fn setup_served(
    dir: tempfile::TempDir,
    store: Arc<LaneAStore>,
    options: WsOptions,
) -> (tempfile::TempDir, Arc<Fake>, String) {
    store.create(&ThreadId::from("t"), created()).unwrap();
    let (cards, _) = broadcast::channel(256);
    let (lines, _) = broadcast::channel(256);
    let host = Arc::new(Fake {
        store,
        cards,
        lines,
        inject_line: std::sync::atomic::AtomicBool::new(false),
        stalled_ms: std::sync::atomic::AtomicU64::new(0),
        terminals: None,
        cursor: crate::cursor::CursorHub::new(),
        caught_up: std::sync::atomic::AtomicUsize::new(0),
        caught_up_signal: tokio::sync::Notify::new(),
        providers: tokio::sync::watch::channel(None).0,
        running: Default::default(),
        ended_streams: Default::default(),
        on_watch: Default::default(),
        remote: Default::default(),
        read_refreshed: Default::default(),
        overflow: Default::default(),
        inbox: tokio::sync::watch::channel(Ok(Arc::default())).0,
        serves_inbox: std::sync::atomic::AtomicBool::new(false),
        attention: Default::default(),
        attention_seq: tokio::sync::watch::channel(0).0,
        attention_served: std::sync::atomic::AtomicU64::new(0),
        serves_attention: std::sync::atomic::AtomicBool::new(false),
        attention_fails: std::sync::atomic::AtomicBool::new(false),
        attention_lost: Default::default(),
        attention_reads: Default::default(),
        answer_bytes: std::sync::atomic::AtomicUsize::new(0),
        store_override: std::sync::Mutex::new(None),
        search: Default::default(),
        fleet_snapshot: std::sync::Mutex::new(None),
        host_status_tick: tokio::sync::watch::channel(0).0,
        screen_relay: Arc::new(crate::screen::relay::TabRelay::with_credential(
            crate::screen::relay::new_credential(),
        )),
    });
    tokio::spawn(host.cursor.clone().run());
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router_with(host.clone(), options);
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (dir, host, format!("ws://{addr}/ws"))
}

/// [retitle] on the store alone, for fixture threads.
fn retitle_in(store: &LaneAStore, id: &str, title: &str) -> goat2_contracts::ThreadCard {
    store
        .append(
            &ThreadId::from(id),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title: Some(title.into()),
                ..Default::default()
            }))],
        )
        .unwrap()
        .card
}

fn card_cursor(frame: &Value) -> CardCursor {
    assert_eq!(frame["type"], "cards_caught_up");
    serde_json::from_value(frame["cursor"].clone()).unwrap()
}

/// Owner ruling (goat2-design c301485, PRD perf.md #6 "큐 초과 판정"): a cards client the
/// queue cap cut off catches up in place from its last cursor. 10,000 cards; the client reads
/// through cards_caught_up and stops reading; 5% of the cards (500, spread over the set, 100
/// of them changed 26 times) change, enough to overflow the cap; then it reads again. No
/// cards_reset; after the live frames that went out before the drop, one catch-up batch of
/// exactly the 500 changed cards, each once at its latest cardSeq and title; then
/// cards_caught_up at the store's cursor. (An epoch change still answers cards_reset:
/// cards_initial_live_and_epoch_reset, through the same cards_answer.)
#[tokio::test]
async fn an_overflowed_cards_client_catches_up_with_exactly_the_changed_cards() {
    // Each store keeps up to 128 append handles open (StoreOptions::max_open_logs) besides its
    // sqlite files: this store's parallel fixture writers next to the parallel ws:: suite's
    // stores ran past a 256 soft limit (ssh and login shells on macOS) with EMFILE. The test
    // raises it like a host start does.
    crate::server::require_open_files(4096);
    // The fixture store skips fsync (10,000 synced creates take minutes on macOS).
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open_unsynced(dir.path()).unwrap().0);
    let (dir, host, url) = setup_on(
        dir,
        store,
        WsOptions {
            queue_cap_bytes: 64 * 1024,
            ..WsOptions::default()
        },
    )
    .await;
    // setup created "t"; 9,999 more make 10,000 cards, created from FIXTURE_WORKERS threads
    // (each create is a few file writes; one at a time took 30-110 s on a loaded Mac, 8
    // threads 20 s on a Mac Studio at load 10).
    const FIXTURE_WORKERS: usize = 16;
    let ids: Vec<String> = std::iter::once("t".to_owned())
        .chain((1..10_000).map(|i| format!("c{i:05}")))
        .collect();
    std::thread::scope(|scope| {
        for part in ids[1..].chunks(ids.len().div_ceil(FIXTURE_WORKERS)) {
            let store = &host.store;
            scope.spawn(move || {
                for id in part {
                    store.create(&ThreadId::new(id.clone()), created()).unwrap();
                }
            });
        }
    });
    let mut ws = connect_slow_reader(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    // Each read phase has one deadline for all its frames: the host builds the 10,000-card
    // answer before its first frame goes out, and the catch-up waits for the client to read
    // megabytes down. Alone each phase takes a few seconds; inside the parallel ws:: suite on a
    // loaded Mac the whole test took over 60 s, so a fixed 2 s or 10 s per frame could fire.
    const PHASE: Duration = Duration::from_secs(120);
    let first_by = tokio::time::Instant::now() + PHASE;
    let mut first = 0usize;
    let cursor = loop {
        let v = read_by(&mut ws, first_by, || {
            format!("no cards_caught_up within {PHASE:?}: {first} of 10,000 cards read")
        })
        .await;
        match v["type"].as_str() {
            Some("card_changed") => first += 1,
            Some("cards_caught_up") => break card_cursor(&v),
            _ => {}
        }
    };
    assert_eq!(first, 10_000);
    // Every 20th card changes (500), every 100th 25 times more (100 cards, 26 changes each):
    // 3,000 changes with a full-length title, about 2.2 MB of card frames while the client
    // does not read. The cap is 64 KB; the socket buffers (the host's 256 KB send buffer, the
    // client's 4 KB) took about 800 KB more on macOS before the first drop. The first change
    // goes to a card changed once, so the catch-up batch starts with its cardSeq.
    // A round changes each of its cards once, so its appends run on FIXTURE_WORKERS threads
    // (3,000 appends one at a time took 9-14 s); its cards then go to the feed in cardSeq
    // order, as the store published them, a millisecond's pause every 8 so the subscription
    // keeps up with the feed. The client reads nothing until every round is done.
    let changed: Vec<&String> = ids.iter().skip(1).step_by(20).collect();
    assert_eq!(changed.len(), 500);
    let pad = "x".repeat(180);
    let mut sent: Vec<(String, u64)> = Vec::new();
    let mut latest: HashMap<String, (u64, String)> = HashMap::new();
    for round in 0..26 {
        let in_round: Vec<&String> = changed
            .iter()
            .enumerate()
            .filter(|(n, _)| round == 0 || n % 5 == 4)
            .map(|(_, id)| *id)
            .collect();
        let change = |id: &str| {
            let title = format!("{id} change {round} {pad}");
            let card = retitle_in(&host.store, id, &title);
            (title, card)
        };
        // The very first change goes alone, so it holds the lowest cardSeq and goes out first:
        // changed[0] changes only in round 0.
        let (alone, parallel) = in_round.split_at(usize::from(round == 0));
        let mut cards: Vec<(String, goat2_contracts::ThreadCard)> =
            alone.iter().map(|id| change(id)).collect();
        std::thread::scope(|scope| {
            let workers: Vec<_> = parallel
                .chunks(parallel.len().div_ceil(FIXTURE_WORKERS))
                .map(|part| {
                    let change = &change;
                    scope.spawn(move || part.iter().map(|id| change(id)).collect::<Vec<_>>())
                })
                .collect();
            for worker in workers {
                cards.extend(worker.join().unwrap());
            }
        });
        cards.sort_by_key(|(_, card)| card.card_seq);
        if round == 0 {
            assert_eq!(cards[0].1.id.as_str(), changed[0].as_str());
        }
        for (title, card) in cards {
            sent.push((card.id.to_string(), card.card_seq));
            latest.insert(card.id.to_string(), (card.card_seq, title));
            host.cards
                .send(CardUpdate::Changed(Arc::new(card)))
                .unwrap();
            if sent.len().is_multiple_of(8) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
    }
    assert_eq!((sent.len(), latest.len()), (3_000, 500));
    let end = host.store.cards_after(None).cursor;
    let mut frames: Vec<(String, u64, String)> = Vec::new();
    let resumed_by = tokio::time::Instant::now() + PHASE;
    let resumed = loop {
        let v = read_by(&mut ws, resumed_by, || {
            format!(
                "no cards_caught_up within {PHASE:?} after {} card frames (last {:?})",
                frames.len(),
                frames.last().map(|(id, seq, _)| (id, seq))
            )
        })
        .await;
        assert_ne!(v["type"], "cards_reset", "{}", v["reason"]);
        match v["type"].as_str() {
            Some("card_changed") => {
                let card: goat2_contracts::ThreadCard =
                    serde_json::from_value(v["card"].clone()).unwrap();
                frames.push((card.id.to_string(), card.card_seq, card.title));
            }
            Some("cards_caught_up") => break card_cursor(&v),
            _ => {}
        }
    };
    assert_eq!(resumed, end, "cards_caught_up at the store's cursor");
    assert_eq!(resumed.epoch, cursor.epoch);
    // The batch starts at the last frame of the first change's card: the live frames before
    // the drop carried it first (if any went out), the batch carries it again.
    let start = frames
        .iter()
        .rposition(|(_, seq, _)| *seq == sent[0].1)
        .expect("the first changed card in the catch-up batch");
    let (live, batch) = frames.split_at(start);
    assert!(
        live.len() < sent.len(),
        "the cap overflowed: {} of {} changes went out live",
        live.len(),
        sent.len()
    );
    assert_eq!(
        live.iter()
            .map(|(id, seq, _)| (id.clone(), *seq))
            .collect::<Vec<_>>(),
        sent[..live.len()],
        "live frames before the drop are the changes in order"
    );
    let mut batch_ids: Vec<&str> = batch.iter().map(|(id, _, _)| id.as_str()).collect();
    batch_ids.sort_unstable();
    batch_ids.dedup();
    assert_eq!(
        (batch.len(), batch_ids.len()),
        (500, 500),
        "the catch-up batch holds each changed card once"
    );
    for (id, seq, title) in batch {
        let (want_seq, want_title) = latest
            .get(id)
            .unwrap_or_else(|| panic!("unchanged card {id} in the catch-up batch"));
        assert_eq!(
            (seq, title),
            (want_seq, want_title),
            "{id} at its latest state"
        );
    }
    // The thread folders go from FIXTURE_WORKERS threads too (the temp dir's own removal, one at a time,
    // took 12-30 s on a loaded Mac).
    let threads = dir.path().join("threads");
    std::thread::scope(|scope| {
        for part in ids.chunks(ids.len().div_ceil(FIXTURE_WORKERS)) {
            let threads = &threads;
            scope.spawn(move || {
                for id in part {
                    std::fs::remove_dir_all(threads.join(id)).unwrap();
                }
            });
        }
    });
    drop(dir);
}

#[tokio::test]
async fn w4_3_skills_mcp_and_agent_tools_over_ws() {
    let dir = tempfile::tempdir().unwrap();
    let (lane_store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(lane_store);
    let mut opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().to_string_lossy().into_owned(),
    );
    // Isolate from the developer machine's real `$HOME` skills directories.
    opts.skills_home_dir = Some(dir.path().join("fake-home"));
    let host = Arc::new(
        crate::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router(host.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let url = format!("ws://{addr}/ws");
    let mut ws = connect(&url).await;
    // A local UI connection to a core Host first receives the computer-use emergency stop state.
    assert_eq!(read(&mut ws).await["type"], "computer_use_state");

    // 1. subscribe_settings reports defaults and externalMcpInjectionEnabled: true.
    write(
        &mut ws,
        json!({"type": "subscribe_settings", "subId": "s1"}),
    )
    .await;
    let initial = read(&mut ws).await;
    assert_eq!(initial["type"], "settings");
    assert_eq!(initial["externalMcpInjectionEnabled"], true);
    assert_eq!(initial["settings"]["agentToolListing"], "core");
    assert_eq!(initial["settings"]["enableAgentThemeWrites"], false);
    assert_eq!(initial["settings"]["disabledBuiltInSkills"], json!([]));
    assert_eq!(initial["settings"]["disabledGlobalSkills"], json!([]));
    assert_eq!(initial["settings"]["mcpServers"], json!({}));

    // 2. update_settings updates AgentTools & disabledGlobalSkills and broadcasts settings.
    write(
        &mut ws,
        json!({
            "type": "update_settings",
            "reqId": "r-upd",
            "clientRequestId": "c-upd",
            "agentToolListing": "core_eval",
            "enableAgentThemeWrites": true,
            "disabledBuiltInSkills": ["goat-docs"],
            "disabledGlobalSkills": ["goat:alpha"]
        }),
    )
    .await;
    let f1 = read(&mut ws).await;
    let f2 = read(&mut ws).await;
    let (cmd_res, settings_frame) = if f1["type"] == "command_result" {
        (f1, f2)
    } else {
        (f2, f1)
    };
    assert_eq!(cmd_res["ok"], true);
    assert_eq!(settings_frame["settings"]["agentToolListing"], "core_eval");
    assert_eq!(settings_frame["settings"]["enableAgentThemeWrites"], true);
    assert_eq!(
        settings_frame["settings"]["disabledBuiltInSkills"],
        json!(["goat-docs"])
    );
    assert_eq!(
        settings_frame["settings"]["disabledGlobalSkills"],
        json!(["goat:alpha"])
    );

    // 3. upsert_mcp_server rejects reserved "goat" (case-insensitive) with structured error.
    for (idx, bad_name) in ["goat", "GOAT"].iter().enumerate() {
        write(
            &mut ws,
            json!({
                "type": "upsert_mcp_server",
                "reqId": format!("r-res-{idx}"),
                "clientRequestId": format!("c-res-{idx}"),
                "name": bad_name,
                "server": {
                    "transport": "stdio",
                    "enabled": true,
                    "command": "npx",
                    "args": [],
                    "env": {}
                }
            }),
        )
        .await;
        let res = read(&mut ws).await;
        assert_eq!(res["type"], "command_result");
        assert_eq!(res["ok"], false);
        assert_eq!(res["error"]["reason"], "invalid_request");
        assert_eq!(
            res["error"]["message"],
            goat2_contracts::RESERVED_MCP_SERVER_NAME_ERROR
        );
    }

    // 4. upsert_mcp_server saves secret ONLY in FileSecretStore, NEVER on wire or settings.json.
    let secret_canary = "Bearer ws-secret-canary-98765";
    write(
        &mut ws,
        json!({
            "type": "upsert_mcp_server",
            "reqId": "r-mcp-1",
            "clientRequestId": "c-mcp-1",
            "name": "linear",
            "server": {
                "transport": "http",
                "enabled": true,
                "url": "https://mcp.linear.app/sse",
                "headers": {
                    "Authorization": { "kind": "value", "value": secret_canary }
                }
            }
        }),
    )
    .await;
    let a = read(&mut ws).await;
    let b = read(&mut ws).await;
    let (mcp_res, mcp_settings) = if a["type"] == "command_result" {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(mcp_res["ok"], true);
    assert!(!mcp_res.to_string().contains(secret_canary));
    assert!(!mcp_settings.to_string().contains(secret_canary));
    assert_eq!(
        mcp_settings["settings"]["mcpServers"]["linear"]["headers"]["Authorization"]["hasValue"],
        true
    );
    let on_disk = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
    assert!(!on_disk.contains(secret_canary));

    // 5. Remove MCP server deletes config and secret file.
    write(
        &mut ws,
        json!({
            "type": "remove_mcp_server",
            "reqId": "r-mcp-del",
            "clientRequestId": "c-mcp-del",
            "name": "linear"
        }),
    )
    .await;
    let a = read(&mut ws).await;
    let b = read(&mut ws).await;
    let (del_res, del_settings) = if a["type"] == "command_result" {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(del_res["ok"], true);
    assert_eq!(del_settings["settings"]["mcpServers"], json!({}));

    // 6. Global skills rescan and remove over WS.
    let skill_dir = dir.path().join("skills").join("alpha");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: Alpha Skill\ndescription: Does alpha things\n---\nBody",
    )
    .unwrap();

    write(
        &mut ws,
        json!({
            "type": "rescan_global_skills",
            "reqId": "r-sk-1",
            "clientRequestId": "c-sk-1"
        }),
    )
    .await;
    let sk_res = read(&mut ws).await;
    assert_eq!(sk_res["ok"], true);
    assert_eq!(
        sk_res["value"]["globalSkills"]["skills"][0]["name"],
        "goat:alpha"
    );
    assert_eq!(
        sk_res["value"]["globalSkills"]["skills"][0]["enabled"],
        false
    );

    write(
        &mut ws,
        json!({
            "type": "remove_global_skill",
            "reqId": "r-sk-del",
            "clientRequestId": "c-sk-del",
            "name": "goat:alpha"
        }),
    )
    .await;
    let a = read(&mut ws).await;
    let b = read(&mut ws).await;
    let (sk_del_res, _) = if a["type"] == "command_result" {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(sk_del_res["ok"], true);
    assert_eq!(sk_del_res["value"]["globalSkills"]["skills"], json!([]));
    assert!(!skill_dir.exists());

    host.shutdown().await;
}

#[tokio::test]
async fn unified_skills_and_zero_prompt_desktop_apps_over_ws() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeDesktopProvider {
        calls: AtomicUsize,
        screen_recording: std::sync::atomic::AtomicBool,
    }
    impl crate::cua::desktop_apps::DesktopAppsProvider for FakeDesktopProvider {
        fn snapshot(
            &self,
            _home_dir: Option<&std::path::Path>,
        ) -> crate::cua::desktop_apps::DesktopAppsSnapshot {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let granted = self.screen_recording.load(Ordering::SeqCst);
            let mut windows_by_pid = std::collections::HashMap::new();
            windows_by_pid.insert(
                202,
                vec![goat2_contracts::DesktopAppWindow {
                    window_id: 77,
                    title: "Design Notes".into(),
                }],
            );
            crate::cua::desktop_apps::DesktopAppsSnapshot {
                running: vec![
                    crate::cua::desktop_apps::RunningAppInfo {
                        name: "GOAT 2 (Dev)".into(),
                        bundle_id: Some("si.goat.goat2.dev".into()),
                        path: Some("/Applications/GOAT 2 (Dev).app".into()),
                        pid: Some(101),
                        frontmost: false,
                    },
                    crate::cua::desktop_apps::RunningAppInfo {
                        name: "Notes".into(),
                        bundle_id: Some("com.apple.Notes".into()),
                        path: Some("/System/Applications/Notes.app".into()),
                        pid: Some(202),
                        frontmost: true,
                    },
                ],
                installed: vec![crate::cua::desktop_apps::InstalledAppInfo {
                    name: "메모".into(),
                    bundle_id: Some("com.apple.Notes".into()),
                    path: "/System/Applications/Notes.app".into(),
                    aliases: vec!["메모".into(), "Notes".into(), "com.apple.Notes".into()],
                    last_used_at: Some("2026-12-01T14:00:00Z".into()),
                    use_count: Some(15),
                }],
                windows_by_pid,
                screen_recording_granted: granted,
                accessibility_granted: granted,
            }
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("workspace");
    let fake_home = dir.path().join("home");
    for (base, folder, body) in [
        (
            &ws_dir.join(".agents/skills"),
            "ws-skill",
            "---\nname: WS Skill\n---\nWS",
        ),
        (
            &dir.path().join("skills"),
            "host-skill",
            "---\nname: Host Skill\n---\nHOST",
        ),
        (
            &fake_home.join(".gemini/config/skills"),
            "cxc-loop",
            "---\nname: cxc-loop\ndescription: Scoped loop\n---\nCXC",
        ),
        (
            &fake_home.join(".codex/skills"),
            "cxc-loop",
            "---\nname: Codex Loop\n---\nCODEX_CXC",
        ),
        (
            &fake_home.join(".claude/skills"),
            "claude-skill",
            "---\nname: Claude\n---\nC",
        ),
        (
            &fake_home.join(".agents/skills"),
            "agents-skill",
            "---\nname: Agents\n---\nA",
        ),
    ] {
        let d = base.join(folder);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("SKILL.md"), body).unwrap();
    }

    let provider = Arc::new(FakeDesktopProvider {
        calls: AtomicUsize::new(0),
        screen_recording: std::sync::atomic::AtomicBool::new(false),
    });
    let (lane_store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(lane_store);
    let mut opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().to_string_lossy().into_owned(),
    );
    opts.skills_home_dir = Some(fake_home);
    opts.desktop_apps_provider = Some(provider.clone());
    opts.serves_desktop_apps = Some(true);
    let host = Arc::new(
        crate::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router(host.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let url = format!("ws://{addr}/ws");
    let mut ws = connect(&url).await;
    // A local UI connection to a core Host first receives the computer-use emergency stop state.
    assert_eq!(read(&mut ws).await["type"], "computer_use_state");

    // 1. Unified rescan_global_skills returns all roots in exact precedence + built-ins.
    write(
        &mut ws,
        json!({
            "type": "rescan_global_skills",
            "reqId": "r-uni-1",
            "clientRequestId": "c-uni-1",
            "cwd": ws_dir.to_string_lossy(),
            "includeBuiltIn": true
        }),
    )
    .await;
    let sk_res = read(&mut ws).await;
    assert_eq!(sk_res["ok"], true, "{sk_res}");
    let entries = sk_res["value"]["globalSkills"]["skills"]
        .as_array()
        .unwrap();
    let pairs: Vec<(&str, &str, &str)> = entries
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap(),
                e["source"].as_str().unwrap(),
                e["slug"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("ws-skill", "workspace", "ws-skill"),
            ("goat:host-skill", "goat", "goat:host-skill"),
            ("cxc-loop", "antigravity", "cxc-loop"),
            ("cxc-loop", "codex", "cxc-loop"),
            ("claude-skill", "claude", "claude-skill"),
            ("agents-skill", "agents", "agents-skill"),
            ("goat-discipline", "builtin", "goat-discipline"),
            ("goat-docs", "builtin", "goat-docs"),
        ]
    );

    // 2. list_desktop_apps is a reserved read: identical repeat reruns fresh (sees flipped
    //    permission state), while changed args under the same key conflict.
    write(
        &mut ws,
        json!({
            "type": "list_desktop_apps",
            "reqId": "r-da-1",
            "clientRequestId": "c-da-key"
        }),
    )
    .await;
    let da1 = read(&mut ws).await;
    assert_eq!(da1["ok"], true, "{da1}");
    assert_eq!(da1["value"]["desktopApps"]["windowTitlesAvailable"], false);
    assert_eq!(
        da1["value"]["desktopApps"]["apps"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        da1["value"]["desktopApps"]["apps"][0]["id"],
        "com.apple.Notes"
    );
    assert_eq!(da1["value"]["desktopApps"]["apps"][0]["name"], "메모");
    assert_eq!(da1["value"]["desktopApps"]["apps"][0]["frontmost"], true);
    assert!(
        da1["value"]["desktopApps"]["apps"][0]
            .get("windows")
            .is_none()
    );

    provider.screen_recording.store(true, Ordering::SeqCst);
    write(
        &mut ws,
        json!({
            "type": "list_desktop_apps",
            "reqId": "r-da-2",
            "clientRequestId": "c-da-key"
        }),
    )
    .await;
    let da2 = read(&mut ws).await;
    assert_eq!(da2["ok"], true, "{da2}");
    assert_eq!(da2["value"]["desktopApps"]["windowTitlesAvailable"], true);
    assert_eq!(
        da2["value"]["desktopApps"]["apps"][0]["windows"][0]["title"],
        "Design Notes"
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);

    // Changing threadId under the same reserved read key must conflict.
    write(
        &mut ws,
        json!({
            "type": "list_desktop_apps",
            "reqId": "r-da-conflict",
            "clientRequestId": "c-da-key",
            "threadId": "thread-1"
        }),
    )
    .await;
    let da_conflict = read(&mut ws).await;
    assert_eq!(da_conflict["ok"], false);
    assert_eq!(da_conflict["error"]["reason"], "idempotency_conflict");

    host.shutdown().await;
}

#[tokio::test]
async fn usage_ledger_ws_subscribe_query_and_mcp_environment_usage() {
    use crate::api::{Caller, EnvironmentUsageArgs, McpHost};
    use crate::providers::usage_ledger::UsageLedgerConfig;

    let dir = tempfile::tempdir().unwrap();
    let fake_home = dir.path().join("home");
    let sessions_dir = fake_home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("12");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    let now_ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    std::fs::write(
        sessions_dir.join("sess-ws.jsonl"),
        format!(
            "{{\"type\":\"turn_context\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"model\":\"gpt-5.4\"}}}}\n\
             {{\"type\":\"event_msg\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":300,\"cached_input_tokens\":100,\"output_tokens\":50,\"reasoning_output_tokens\":0,\"total_tokens\":450}}}}}}}}\n"
        ),
    )
    .unwrap();

    let (lane_store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(lane_store);
    let mut opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().display().to_string(),
    );
    opts.usage_ledger_config = Some(UsageLedgerConfig::new(
        &fake_home,
        Some(dir.path().to_path_buf()),
    ));
    let host = Arc::new(
        crate::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );
    host.start(&[]).await.unwrap();

    let app = router(host.clone());
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let url = format!("ws://{addr}/ws");

    let mut ws = connect(&url).await;

    // 1. subscribe_usage immediately delivers a Usage frame and then receives the scanned update.
    write(&mut ws, json!({"type": "subscribe_usage", "subId": "u1"})).await;
    let first = read_until(&mut ws, |f| f["type"] == "usage" && f["subId"] == "u1").await;
    let populated = if first["snapshot"]["all"]["totals"]["eventCount"]
        .as_u64()
        .unwrap_or(0)
        >= 1
    {
        first
    } else {
        read_until(&mut ws, |f| {
            f["type"] == "usage"
                && f["subId"] == "u1"
                && f["snapshot"]["all"]["totals"]["eventCount"]
                    .as_u64()
                    .unwrap_or(0)
                    >= 1
        })
        .await
    };
    assert_eq!(populated["snapshot"]["today"]["totals"]["totalTokens"], 350);
    assert_eq!(
        populated["snapshot"]["today"]["byDay"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // 2. query_usage with refresh: true picks up newly written session logs.
    std::fs::write(
        sessions_dir.join("sess-ws-2.jsonl"),
        format!(
            "{{\"type\":\"turn_context\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"model\":\"gpt-5.4\"}}}}\n\
             {{\"type\":\"event_msg\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":200,\"cached_input_tokens\":0,\"output_tokens\":50,\"reasoning_output_tokens\":0,\"total_tokens\":250}}}}}}}}\n"
        ),
    )
    .unwrap();
    write(
        &mut ws,
        json!({"type": "query_usage", "reqId": "q1", "refresh": true}),
    )
    .await;
    let res = read_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "q1"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(
        res["value"]["usageLedger"]["all"]["totals"]["eventCount"],
        2
    );
    assert_eq!(
        res["value"]["usageLedger"]["all"]["totals"]["totalTokens"],
        600
    );

    // 3. MCP environment.usage returns single window or full snapshot.
    let caller = Caller {
        thread_id: ThreadId::from("thr-test"),
        run_id: goat2_contracts::RunId::from("run-test"),
        process_generation: 1,
        kind: goat2_contracts::ThreadKind::User,
    };
    let single = host
        .environment_usage(
            &caller,
            EnvironmentUsageArgs {
                window: Some(goat2_contracts::UsageLedgerWindow::Today),
                refresh: Some(false),
                ..Default::default()
            },
        )
        .await;
    let single_val = serde_json::to_value(&single).unwrap();
    assert_eq!(single_val["status"], "ok");
    assert_eq!(single_val["value"]["window"], "today");
    assert_eq!(single_val["value"]["bucket"]["totals"]["totalTokens"], 600);

    let q90 = host
        .environment_usage(
            &caller,
            EnvironmentUsageArgs {
                window: Some(goat2_contracts::UsageLedgerWindow::Quarter90d),
                refresh: Some(false),
                ..Default::default()
            },
        )
        .await;
    let q90_val = serde_json::to_value(&q90).unwrap();
    assert_eq!(q90_val["status"], "ok");
    assert_eq!(q90_val["value"]["window"], "quarter90d");
    assert_eq!(q90_val["value"]["bucket"]["totals"]["totalTokens"], 600);

    let fleet_rollup = host
        .environment_usage(
            &caller,
            EnvironmentUsageArgs {
                window: Some(goat2_contracts::UsageLedgerWindow::Quarter90d),
                refresh: Some(false),
                fleet: Some(true),
                host: None,
            },
        )
        .await;
    let fleet_val = serde_json::to_value(&fleet_rollup).unwrap();
    assert_eq!(fleet_val["status"], "ok", "{fleet_val}");
    assert_eq!(fleet_val["value"]["reachableHosts"], 1);
    assert_eq!(fleet_val["value"]["unreachableHosts"], 0);
    assert_eq!(
        fleet_val["value"]["combinedBucket"]["totals"]["totalTokens"],
        600
    );

    let bad_combo = host
        .environment_usage(
            &caller,
            EnvironmentUsageArgs {
                window: None,
                refresh: None,
                fleet: Some(true),
                host: Some("local".to_owned()),
            },
        )
        .await;
    let bad_val = serde_json::to_value(&bad_combo).unwrap();
    assert_eq!(bad_val["status"], "error");
    assert_eq!(bad_val["error"]["code"], "invalid_request");
    assert_eq!(bad_val["error"]["reason"], "invalid_arguments");

    let full = host
        .environment_usage(
            &caller,
            EnvironmentUsageArgs {
                window: None,
                refresh: Some(false),
                ..Default::default()
            },
        )
        .await;
    let full_val = serde_json::to_value(&full).unwrap();
    assert_eq!(full_val["status"], "ok");
    assert_eq!(full_val["value"]["all"]["totals"]["totalTokens"], 600);
    assert!(full_val["value"]["week7d"].is_object());
    assert!(full_val["value"]["month30d"].is_object());
    assert!(full_val["value"]["quarter90d"].is_object());

    // 4. MCP host.diagnostics and authenticated GET /diagnostics wire read exposure.
    let mcp_diag = host
        .mcp_host_diagnostics(
            &caller,
            crate::api::HostDiagnosticsArgs {
                include_logs: Some(true),
                log_limit: Some(25),
                rescan_storage: Some(true),
                ..Default::default()
            },
        )
        .await;
    let mcp_diag_val = serde_json::to_value(&mcp_diag).unwrap();
    assert_eq!(mcp_diag_val["status"], "ok", "{mcp_diag_val}");
    assert!(mcp_diag_val["value"]["hostPid"].as_u64().unwrap_or(0) > 0);
    assert!(mcp_diag_val["value"]["storage"].is_object());
    assert!(
        mcp_diag_val["value"]["recentLogs"]
            .as_array()
            .is_some_and(|logs| !logs.is_empty()),
        "startup entry logged to host.jsonl: {mcp_diag_val}"
    );

    let diag_url = format!("http://{addr}/diagnostics?includeLogs=true&logLimit=10");
    let unauth = reqwest::Client::new().get(&diag_url).send().await.unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    let wrong_token = reqwest::Client::new()
        .get(&diag_url)
        .bearer_auth("wrong-token")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_token.status(), reqwest::StatusCode::UNAUTHORIZED);

    let authed = reqwest::Client::new()
        .get(&diag_url)
        .bearer_auth("secret")
        .send()
        .await
        .unwrap();
    assert_eq!(authed.status(), reqwest::StatusCode::OK);
    let http_diag: Value = authed.json().await.unwrap();
    assert_eq!(http_diag["hostPid"], mcp_diag_val["value"]["hostPid"]);
    assert!(http_diag["hostLog"]["ringLen"].as_u64().unwrap_or(0) >= 1);

    write(&mut ws, json!({"type": "unsubscribe", "subId": "u1"})).await;
    drop(ws);
    server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn appearance_store_mutations_emit_ws_appearance_updated_frames() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
    let opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().display().to_string(),
    );
    let host = Arc::new(
        crate::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router(host.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let url = format!("ws://{addr}/ws");
    let mut ws = connect(&url).await;

    // First frame on local UI connect remains computer_use_state (no unsolicited appearance frame).
    assert_eq!(read(&mut ws).await["type"], "computer_use_state");

    // 1. Mutating environment theme emits `appearance_updated` with the new theme record.
    host.inner
        .appearance
        .set_environment_theme(goat2_contracts::EnvironmentThemeRecord {
            id: "studio-night".into(),
            label: "Studio Night".into(),
            appearance: "dark".into(),
            colors: std::collections::BTreeMap::from([
                ("canvas".into(), "#141414".into()),
                ("text".into(), "#ececec".into()),
            ]),
            variants: None,
            css: Some(".panel { color: #ececec; }".into()),
            updated_at: "2026-12-01T00:00:00Z".into(),
        })
        .unwrap();
    let theme_frame = read(&mut ws).await;
    assert_eq!(theme_frame["type"], "appearance_updated", "{theme_frame}");
    assert_eq!(theme_frame["appearance"]["themeId"], "studio-night");
    assert_eq!(
        theme_frame["appearance"]["environmentTheme"]["label"],
        "Studio Night"
    );

    // 2. Mutating machine color emits `appearance_updated` carrying the updated machineColor.
    host.inner
        .appearance
        .set_machine_color(goat2_contracts::MachineColorRecord {
            color: Some("#0169cc".into()),
            label: Some("Cobalt".into()),
            updated_at: Some("2026-12-01T00:00:01Z".into()),
        })
        .unwrap();
    let color_frame = read(&mut ws).await;
    assert_eq!(color_frame["type"], "appearance_updated", "{color_frame}");
    assert_eq!(
        color_frame["appearance"]["machineColor"]["color"],
        "#0169cc"
    );
    assert_eq!(color_frame["appearance"]["machineColor"]["label"], "Cobalt");

    // 3. Clearing the environment theme emits `appearance_updated` with environmentTheme absent.
    host.inner.appearance.clear_environment_theme().unwrap();
    let clear_frame = read(&mut ws).await;
    assert_eq!(clear_frame["type"], "appearance_updated", "{clear_frame}");
    assert!(clear_frame["appearance"].get("environmentTheme").is_none());
    assert_eq!(
        clear_frame["appearance"]["machineColor"]["color"],
        "#0169cc"
    );

    drop(ws);
    server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn live_host_status_advertises_secrets_capability() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
    let opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().display().to_string(),
    );
    let host = Arc::new(
        crate::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );
    assert!(host.serves_secrets());
    assert!(WsHost::serves_secrets(host.as_ref()));

    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router(host.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let url = format!("ws://{addr}/ws");
    let mut ws = connect(&url).await;

    assert_eq!(read(&mut ws).await["type"], "computer_use_state");

    write(
        &mut ws,
        json!({
            "type": "subscribe_host_status",
            "subId": "sub-secrets-cap"
        }),
    )
    .await;
    let status_frame = read(&mut ws).await;
    assert_eq!(status_frame["type"], "host_status", "{status_frame}");
    assert_eq!(status_frame["subId"], "sub-secrets-cap");
    assert_eq!(
        status_frame["secrets"],
        json!(true),
        "live host must advertise secrets: true in host_status: {status_frame}"
    );

    drop(ws);
    server.abort();
    host.shutdown().await;
}

/// push/1 (lane goat2_perf_host_push): host_status.push is true only on a host that serves it, and only there does
/// set_push take effect. None: the default options, on unless GOAT2_PUSH opts out.
#[tokio::test]
async fn ws_host_status_push_follows_the_switch() {
    for switch in [Some(false), Some(true), None] {
        let push = switch.unwrap_or_else(|| {
            crate::ws::push_from_env(std::env::var("GOAT2_PUSH").ok().as_deref())
        });
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> =
            Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
        let opts = crate::core::HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "secret".into(),
            dir.path().display().to_string(),
        );
        let host = Arc::new(
            crate::core::Host::open_with_factories(
                opts,
                store,
                std::collections::BTreeMap::new(),
                crate::stall::StallRecorder::open(dir.path()).unwrap(),
            )
            .unwrap(),
        );
        let listener = super::test_listener();
        let addr = listener.local_addr().unwrap();
        let mut options = crate::ws::WsOptions::default();
        if let Some(push) = switch {
            options.push = push;
        }
        let router = crate::ws::router_with(host.clone(), options);
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut ws = connect(&format!("ws://{addr}/ws")).await;
        assert_eq!(read(&mut ws).await["type"], "computer_use_state");
        write(&mut ws, json!({"type": "set_push", "coalesceMs": 300})).await;
        write(
            &mut ws,
            json!({"type": "subscribe_host_status", "subId": "s"}),
        )
        .await;
        let mut frame = read(&mut ws).await;
        if !push {
            assert_eq!(
                (frame["type"].as_str(), frame["code"].as_str()),
                (Some("error"), Some("not_available")),
                "{frame}"
            );
            frame = read(&mut ws).await;
        }
        assert_eq!(frame["type"], "host_status", "{frame}");
        assert_eq!(
            frame.get("push").cloned(),
            push.then_some(json!(true)),
            "{frame}"
        );
        drop(ws);
        server.abort();
        host.shutdown().await;
    }
}

#[tokio::test]
async fn ws_subscribe_preview_frames_streams_masks_and_unsubscribes() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
    let emergency_stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let private_mode = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let signal = crate::cua::live_frames::LiveStateSignal::new();
    let hub = crate::cua::live_frames::FakeE2eFrameSource::build_hub(
        emergency_stopped.clone(),
        private_mode.clone(),
        signal.clone(),
    );

    let mut opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().display().to_string(),
    );
    opts.preview_frames = Some(hub.clone());
    let host = Arc::new(
        crate::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );

    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router(host.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let url = format!("ws://{addr}/ws");
    let mut ws = connect(&url).await;

    assert_eq!(read(&mut ws).await["type"], "computer_use_state");

    write(
        &mut ws,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-1",
            "threadId": "t-1",
            "bundleId": "com.apple.Notes",
            "target": "Notes",
            "maxWidth": 480,
            "frameIntervalMs": 500
        }),
    )
    .await;

    let frame1 = read(&mut ws).await;
    assert_eq!(frame1["type"], "preview_frame", "{frame1}");
    assert_eq!(frame1["subId"], "pf-1");
    assert_eq!(frame1["threadId"], "t-1");
    assert_eq!(frame1["event"]["type"], "frame");
    assert_eq!(frame1["event"]["mime"], "image/jpeg");
    assert!(
        frame1["event"]["data"]
            .as_str()
            .is_some_and(|d| d.starts_with("/9j/")),
        "expected valid JPEG base64: {frame1}"
    );

    // Privacy mask transition immediately emits Unavailable(private).
    private_mode.store(true, std::sync::atomic::Ordering::Release);
    signal.bump();
    let mut saw_private = false;
    for _ in 0..4 {
        let next = read(&mut ws).await;
        if next["type"] == "preview_frame"
            && next["event"]["type"] == "unavailable"
            && next["event"]["reason"] == "private"
        {
            saw_private = true;
            break;
        }
    }
    assert!(saw_private, "expected preview_frame unavailable=private");

    // Unsubscribe drops viewer count back to 0.
    write(&mut ws, json!({"type": "unsubscribe", "subId": "pf-1"})).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while hub.viewer_count() > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "viewer did not unregister after unsubscribe"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    drop(ws);
    server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn ws_subscribe_preview_frames_without_hub_answers_unsupported() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
    let opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().display().to_string(),
    );
    let host = Arc::new(
        crate::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );

    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router(host.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let url = format!("ws://{addr}/ws");
    let mut ws = connect(&url).await;

    assert_eq!(read(&mut ws).await["type"], "computer_use_state");
    write(
        &mut ws,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-none",
            "threadId": "t-1"
        }),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(reply["type"], "preview_frame");
    assert_eq!(reply["subId"], "pf-none");
    assert_eq!(reply["event"]["type"], "unavailable");
    assert_eq!(reply["event"]["reason"], "unsupported");

    drop(ws);
    server.abort();
    host.shutdown().await;
}

/// The peer router tests that bind the control plane's drain registry (from `ws/peer_tests.rs`).
mod peer_router {
    use std::collections::BTreeSet;

    use super::*;
    use crate::ws::peer::{
        PEER_THREAD_PATH, Peer, PeerAccess, PeerCapability, peer_io, peer_router, serve_peers,
    };

    type PeerSocket = WebSocketStream<tokio::io::DuplexStream>;

    fn members(nodes: &[&str]) -> BTreeSet<String> {
        nodes.iter().map(|n| (*n).to_owned()).collect()
    }

    /// A peer router serving this fake host, fed streams through the returned sender (as Pen deliveries would be).
    fn serve(
        host: &Arc<Fake>,
        access: &Arc<PeerAccess>,
    ) -> mpsc::Sender<(crate::ws::peer::PeerIo, Peer)> {
        let (tx, rx) = mpsc::channel(8);
        let router = peer_router(host.clone(), access.clone(), WsOptions::default());
        tokio::spawn(serve_peers(rx, router));
        tx
    }

    /// Connect as `node` over an in-memory stream to `path`.
    async fn dial(
        streams: &mpsc::Sender<(crate::ws::peer::PeerIo, Peer)>,
        node: &str,
        path: &str,
    ) -> Result<PeerSocket, tokio_tungstenite::tungstenite::Error> {
        let (client, server) = tokio::io::duplex(1 << 16);
        streams
            .send((
                peer_io(Vec::new(), server),
                Peer {
                    node_id: node.into(),
                    name: node.into(),
                },
            ))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://peer{path}"), client).await?;
        // every peer stream opens with this host's mesh_hello, exactly once
        let hello = next_frame(&mut ws).await.expect("mesh_hello first");
        assert_eq!(hello["type"], "mesh_hello", "{hello}");
        assert_eq!(hello["machine"]["nodeId"], "this-host");
        assert_eq!(
            hello["hello"]["protocolVersion"],
            crate::ws::peer::MESH_PROTOCOL
        );
        if path == PEER_THREAD_PATH {
            assert!(
                hello["hello"]["capabilities"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c == "ui_thread_view/1")
            );
        }
        Ok(ws)
    }

    /// The next text frame (None once the stream ends); the peer stream's pings are answered and
    /// skipped ([crate::ws::test_ping]).
    async fn next_frame(ws: &mut PeerSocket) -> Option<Value> {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("a frame within 5 s")?;
            let frame: Value = match msg {
                Ok(ClientMessage::Text(t)) => serde_json::from_str(&t).unwrap(),
                _ => return None,
            };
            if !test_ping::answered_ping(ws, &frame).await {
                return Some(frame);
            }
        }
    }

    #[tokio::test]
    async fn bound_drain_registry_is_single_source_of_truth_and_preserves_running_rpc_streams() {
        use crate::control::machine::MachineDrainRegistry;
        use crate::ws::peer::{PEER_HOST_STATUS_PATH, PEER_RPC_PATH};
        use goat2_fleet::admission::DrainState;

        let (dir, host, _url) = setup().await;
        let registry = Arc::new(MachineDrainRegistry::load(dir.path()));
        let access = PeerAccess::new("self");
        access.set_members(members(&["self", "peer"]));
        access.bind_drain_registry(registry.clone(), "this-host".to_owned());

        let streams = serve(&host, &access);

        // Active registry allows /mesh/rpc and reports drainState = "active".
        assert_eq!(access.drain_state(), DrainState::Active);
        assert!(access.peer_may("peer", PeerCapability::RemoteDispatch));
        let mut rpc_ws = dial(&streams, "peer", PEER_RPC_PATH).await.unwrap();

        // Cordoning via MachineDrainRegistry updates drain_state() and /mesh/host_status immediately
        // while keeping the open /mesh/rpc stream alive for in-flight RPCs.
        assert_eq!(registry.cordon("this-host"), Ok(DrainState::Cordoned));
        assert_eq!(access.drain_state(), DrainState::Cordoned);
        assert!(access.peer_may("peer", PeerCapability::RemoteDispatch));
        assert!(access.peer_may("peer", PeerCapability::ReadHostStatus));

        let mut status_ws = dial(&streams, "peer", PEER_HOST_STATUS_PATH).await.unwrap();
        let status = next_frame(&mut status_ws).await.expect("status payload");
        assert_eq!(status["drainState"], "cordoned");

        // Open /mesh/rpc stream stays alive and continues answering status requests while cordoned.
        rpc_ws
            .send(ClientMessage::Text(
                json!({
                    "reqId": "st-1",
                    "body": {
                        "op": "status_thread",
                        "callerThreadId": "thr_caller",
                        "threadId": "thr_missing"
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let st_reply = next_frame(&mut rpc_ws)
            .await
            .expect("open /mesh/rpc stays alive when cordoned");
        assert_eq!(st_reply["reqId"], "st-1");

        // Begin drain via registry updates drain_state() and /mesh/host_status while keeping RPC open.
        assert_eq!(
            registry.begin_drain("this-host", 1),
            Ok(DrainState::Draining)
        );
        assert_eq!(access.drain_state(), DrainState::Draining);
        let mut draining_status_ws = dial(&streams, "peer", PEER_HOST_STATUS_PATH).await.unwrap();
        let draining_status = next_frame(&mut draining_status_ws)
            .await
            .expect("draining status payload");
        assert_eq!(draining_status["drainState"], "draining");

        // Uncordoning restores Active state consistently.
        assert_eq!(registry.uncordon("this-host"), Ok(DrainState::Active));
        assert_eq!(access.drain_state(), DrainState::Active);
        let mut active_status_ws = dial(&streams, "peer", PEER_HOST_STATUS_PATH).await.unwrap();
        let active_status = next_frame(&mut active_status_ws)
            .await
            .expect("active status payload");
        assert_eq!(active_status["drainState"], "active");
    }

    #[tokio::test]
    async fn corrupt_bound_drain_registry_fails_closed_to_cordoned_status_while_preserving_rpc_stream()
     {
        use crate::control::machine::MachineDrainRegistry;
        use crate::ws::peer::{PEER_HOST_STATUS_PATH, PEER_RPC_PATH};
        use goat2_fleet::admission::{
            AdmitContext, AdmitDecision, DrainState, FencedRefusal, PlacementKey,
        };

        let (dir, host, _url) = setup().await;
        let mesh_dir = dir.path().join("mesh");
        std::fs::create_dir_all(&mesh_dir).unwrap();
        std::fs::write(mesh_dir.join("drain-state.json"), b"{corrupt json").unwrap();

        let registry = Arc::new(MachineDrainRegistry::load(dir.path()));
        assert!(registry.is_corrupt());
        assert!(registry.corrupt_reason().is_some());

        let access = PeerAccess::new("self");
        access.set_members(members(&["self", "peer"]));
        access.bind_drain_registry(registry.clone(), "this-host".to_owned());

        assert_eq!(access.drain_state(), DrainState::Cordoned);
        assert!(access.peer_may("peer", PeerCapability::RemoteDispatch));
        assert!(access.peer_may("peer", PeerCapability::ReadHostStatus));

        // Placement admission against the corrupt registry fails closed to Cordoned.
        let decision = registry.admit_placement(
            "this-host",
            None,
            PlacementKey {
                owner_key: "corrupt:1".to_owned(),
                attempt: 1,
                issued_at_ms: 1_790_000_000_000,
                fence: 1,
            },
            "peer",
            "digest",
            &AdmitContext {
                now_ms: 1_790_000_000_000,
                watermark_ms: 0,
                placer_rows: 0,
                cordoned: false,
                pending: 0,
                live: 0,
                max_threads: None,
            },
        );
        assert!(matches!(
            decision,
            AdmitDecision::RefusedFenced(row) if row.refused == Some(FencedRefusal::Cordoned)
        ));

        let streams = serve(&host, &access);
        let mut status_ws = dial(&streams, "peer", PEER_HOST_STATUS_PATH).await.unwrap();
        let status = next_frame(&mut status_ws).await.expect("status payload");
        assert_eq!(status["drainState"], "cordoned");

        // /mesh/rpc remains open for existing work / status RPCs instead of dropping the stream.
        let mut rpc_ws = dial(&streams, "peer", PEER_RPC_PATH).await.unwrap();
        rpc_ws
            .send(ClientMessage::Text(
                json!({
                    "reqId": "status-corrupt-1",
                    "body": {
                        "op": "status_thread",
                        "callerThreadId": "thr_caller",
                        "threadId": "thr_missing"
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let reply = next_frame(&mut rpc_ws)
            .await
            .expect("open /mesh/rpc stays alive on corrupt drain registry");
        assert_eq!(reply["reqId"], "status-corrupt-1");
    }
}

/// The phone router tests that open a whole `Host` (from `ws/phone.rs`).
mod phone {
    // `ws/phone.rs`'s own imports (its tests reached them through `super::*`), then its tests module's.
    use std::sync::Arc;
    use std::time::Duration;

    use axum::http::StatusCode;
    use base64::Engine as _;
    use futures_util::SinkExt;
    use goat2_mesh::pen::ServiceClient;
    use tokio::sync::mpsc;

    use crate::assets::AssetService;
    use crate::phones::Phones;
    use crate::speech::SpeechService;
    use crate::ws::WsOptions;
    use crate::ws::peer::{PeerIo, peer_io};

    use async_trait::async_trait;
    use futures_util::StreamExt as _;
    use goat2_contracts::attachment_upload::{AttachmentImageMimeType, AttachmentUploadRequest};
    use goat2_contracts::{EngineConfig, ModelSelection, ThreadCreated, ThreadId};
    use serde_json::json;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use crate::assets::AssetSource;
    use crate::assets::uploads::AttachmentUploads;
    use crate::speech::{
        AccelerationPreference, AccelerationStateMachine, ActiveAccelerator, SpeechBackend,
        SpeechBackendError, SpeechServerEvent, SpeechSessionConfig,
    };
    use crate::store::{LaneAStore, ThreadStore as _};
    use crate::ws::phone::*;

    #[tokio::test]
    async fn phone_ws_streams_cua_state_allows_stop_denies_resume_and_rejects_untrusted_origin() {
        use futures_util::StreamExt as _;
        use tokio_tungstenite::tungstenite::{self, Message as WsMsg};

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_path_buf();
        let phone_id = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let phone_key = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";

        std::fs::create_dir_all(data_dir.join("mesh")).unwrap();
        std::fs::write(
            data_dir.join("mesh/phones.json"),
            serde_json::to_vec(&json!({
                "phones": [{
                    "id": phone_id,
                    "noisePub": phone_key,
                    "name": "Test Phone",
                    "platform": "ios",
                    "pairedAt": "2026-12-01T00:00:00Z"
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let mut opts =
            crate::core::HostOptions::new(data_dir.clone(), 1, "ui-token".into(), "/tmp".into());
        opts.memory_sample = Duration::from_secs(3600);
        let (store, _) = crate::store::LaneAStore::open_unsynced(&data_dir).unwrap();
        let fake = crate::engine::fake::FakeEngine::new(crate::engine::fake::FakeScript::default());
        let stall = crate::stall::StallRecorder::open(&data_dir).unwrap();
        let host = Arc::new(
            crate::core::Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap(),
        );
        let machine: goat2_contracts::MachineRef = serde_json::from_value(json!({
            "nodeId": "host-env-1",
            "name": "Host Machine"
        }))
        .unwrap();
        host.set_machine(machine);

        let phones = Arc::new(Phones::load(&data_dir));
        let gate = PhoneGate::new();
        let (stream_tx, stream_rx) = mpsc::channel(8);
        let server = tokio::spawn(serve_phones(
            stream_rx,
            phone_router(host.clone(), phones, gate.clone(), WsOptions::default()),
        ));

        // 1. Untrusted Origin header on /ws upgrade is rejected with HTTP 403.
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        stream_tx
            .send((
                peer_io(Vec::new(), server_io),
                ServiceClient {
                    id: phone_id.into(),
                    noise_pub: phone_key.into(),
                },
            ))
            .await
            .unwrap();
        let bad_req = tungstenite::http::Request::builder()
            .uri(format!("ws://pen{PHONE_WS_PATH}"))
            .header("Host", "pen")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .header("Origin", "https://evil.example")
            .body(())
            .unwrap();
        let err = tokio_tungstenite::client_async(bad_req, client_io)
            .await
            .expect_err("untrusted origin must be rejected on phone WS upgrade");
        match err {
            tungstenite::Error::Http(resp) => assert_eq!(resp.status(), StatusCode::FORBIDDEN),
            other => panic!("expected HTTP 403 rejection, got {other:?}"),
        }

        // 2. Native mobile client (no Origin) upgrades, gets PhoneHello first, then ComputerUseState.
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        stream_tx
            .send((
                peer_io(Vec::new(), server_io),
                ServiceClient {
                    id: phone_id.into(),
                    noise_pub: phone_key.into(),
                },
            ))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), client_io)
                .await
                .expect("native phone connects");

        async fn read_json(
            ws: &mut tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>,
        ) -> serde_json::Value {
            loop {
                let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                    .await
                    .expect("frame timeout")
                    .expect("stream open")
                    .expect("valid ws frame");
                if let WsMsg::Text(text) = msg {
                    return serde_json::from_str::<serde_json::Value>(&text).unwrap();
                }
            }
        }

        let first = read_json(&mut ws).await;
        assert_eq!(
            first["type"], "phone_hello",
            "first frame must be phone_hello"
        );
        // push/1 is advertised under the default options unless GOAT2_PUSH opts out
        let push = crate::ws::push_from_env(std::env::var("GOAT2_PUSH").ok().as_deref());
        assert_eq!(
            first["hello"]["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!(goat2_contracts::PUSH_CAPABILITY)),
            push,
            "{first}"
        );

        let initial_cua = read_json(&mut ws).await;
        assert_eq!(
            initial_cua["type"], "computer_use_state",
            "phone socket must receive initial computer_use_state frame"
        );
        assert_eq!(initial_cua["emergencyStopped"], false);

        // 3. StopComputerUse is allowed from phone socket and streams updated state.
        ws.send(WsMsg::Text(
            json!({
                "type": "stop_computer_use",
                "reqId": "req-stop-1",
                "clientRequestId": "cid-stop-1",
                "reason": "mobile_emergency_stop"
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

        let mut saw_stop_ok = false;
        let mut saw_stopped_state = false;
        while !(saw_stop_ok && saw_stopped_state) {
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-stop-1" {
                assert_eq!(frame["ok"], true, "{frame}");
                assert_eq!(frame["value"]["computerUseState"]["emergencyStopped"], true);
                saw_stop_ok = true;
            } else if frame["type"] == "computer_use_state" && frame["emergencyStopped"] == true {
                saw_stopped_state = true;
            }
        }

        // 4. ResumeComputerUse is strictly rejected on phone socket (desktop-only).
        ws.send(WsMsg::Text(
            json!({
                "type": "resume_computer_use",
                "reqId": "req-resume-1",
                "clientRequestId": "cid-resume-1"
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let resume_reply = loop {
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-resume-1" {
                break frame;
            }
        };
        assert_eq!(resume_reply["ok"], false, "{resume_reply}");
        assert_eq!(resume_reply["error"]["code"], "permission_denied");
        assert_eq!(resume_reply["error"]["reason"], "not_authorized");
        assert!(
            host.inner.computer_use_state.borrow().emergency_stopped,
            "rejected phone resume must not un-stop computer use"
        );

        // 5. Secrets management commands are rejected on phone socket and never leak canary values.
        let canary = "canary-super-secret-value-9f8e7d6c";
        ws.send(WsMsg::Text(
            json!({
                "type": "create_secret",
                "reqId": "req-sec-1",
                "clientRequestId": "cid-sec-1",
                "name": "MOBILE_BLOCKED",
                "scope": "global",
                "value": canary
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let secret_reply = loop {
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-sec-1" {
                break frame;
            }
        };
        assert_eq!(secret_reply["ok"], false, "{secret_reply}");
        assert_eq!(secret_reply["error"]["code"], "permission_denied");
        assert_eq!(secret_reply["error"]["reason"], "not_authorized");
        assert!(!secret_reply.to_string().contains(canary));

        gate.close_all();
        server.abort();
    }

    struct EchoSpeechBackend;

    #[async_trait]
    impl SpeechBackend for EchoSpeechBackend {
        async fn transcribe_chunk(
            &self,
            _session_id: &str,
            _config: &SpeechSessionConfig,
            _pcm16: &[u8],
            _accelerator: &ActiveAccelerator,
        ) -> Result<Option<String>, SpeechBackendError> {
            Ok(Some("partial".to_owned()))
        }

        async fn finish_session(
            &self,
            _session_id: &str,
            config: &SpeechSessionConfig,
            total_bytes: u64,
            _accelerator: &ActiveAccelerator,
        ) -> Result<String, SpeechBackendError> {
            Ok(format!("ok:{total_bytes}@{}", config.sample_rate_hz))
        }
    }

    fn make_test_wav(sample_rate_hz: u32, pcm_bytes: &[u8]) -> Vec<u8> {
        let data_len = pcm_bytes.len() as u32;
        let riff_size = 36 + data_len;
        let byte_rate = sample_rate_hz * 2;
        let mut out = Vec::with_capacity(44 + pcm_bytes.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_size.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&sample_rate_hz.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes()); // block align
        out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(pcm_bytes);
        out
    }

    async fn send_raw_http(
        streams: &mpsc::Sender<(PeerIo, ServiceClient)>,
        client: &ServiceClient,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, String, Vec<u8>) {
        let (mut client_io, server_io) = tokio::io::duplex(1 << 16);
        streams
            .send((peer_io(Vec::new(), server_io), client.clone()))
            .await
            .unwrap();
        let mut req =
            format!("{method} {path} HTTP/1.1\r\nHost: pen.invalid\r\nConnection: close\r\n");
        for (k, v) in extra_headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if !extra_headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        {
            req.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        req.push_str("\r\n");
        let body_owned = body.to_vec();
        let write_task = tokio::spawn(async move {
            let _ = client_io.write_all(req.as_bytes()).await;
            let _ = client_io.write_all(&body_owned).await;
            let _ = client_io.flush().await;
            let mut resp = Vec::new();
            let _ = client_io.read_to_end(&mut resp).await;
            resp
        });
        let raw = tokio::time::timeout(Duration::from_secs(5), write_task)
            .await
            .expect("http response within 5s")
            .expect("http task joined");
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP header separator");
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status: u16 = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body_bytes = raw[split + 4..].to_vec();
        (status, head, body_bytes)
    }

    struct PhoneTestHarness {
        _dir: tempfile::TempDir,
        streams: mpsc::Sender<(PeerIo, ServiceClient)>,
        phones: Arc<Phones>,
        gate: PhoneGate,
        assets: Arc<AssetService>,
        uploads: Arc<AttachmentUploads>,
        thread_id: ThreadId,
        paired: ServiceClient,
        unlisted: ServiceClient,
        server_task: tokio::task::JoinHandle<()>,
        host: Arc<crate::core::Host>,
    }

    impl Drop for PhoneTestHarness {
        fn drop(&mut self) {
            self.gate.close_all();
            self.server_task.abort();
        }
    }

    async fn start_phone_harness(speech_attached: bool) -> PhoneTestHarness {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().to_path_buf();
        let (store, _) = LaneAStore::open_unsynced(&data).unwrap();
        let store = Arc::new(store);
        let thread_id = ThreadId::from("th-phone-test");
        store
            .create(
                &thread_id,
                ThreadCreated {
                    title: "Phone test".into(),
                    engine: EngineConfig {
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "gpt-5".into(),
                            options: None,
                        },
                        cwd: data.display().to_string(),
                        ..super::created().engine
                    },
                    ..super::created()
                },
            )
            .unwrap();
        let host = Arc::new(
            crate::core::Host::open(
                crate::core::HostOptions::new(
                    data.clone(),
                    1,
                    "secret-ui-token".into(),
                    data.display().to_string(),
                ),
                store.clone(),
                Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
                crate::stall::StallRecorder::open(&data).unwrap(),
            )
            .unwrap(),
        );
        let assets = host.inner.assets.clone();
        let uploads = host.inner.uploads.clone();
        let speech = if speech_attached {
            SpeechService::with_components(
                data.clone(),
                "secret-ui-token".into(),
                Arc::new(EchoSpeechBackend),
                AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
            )
        } else {
            SpeechService::new(data.clone(), "secret-ui-token".into())
        };
        let phones = Arc::new(Phones::in_memory());
        let paired = ServiceClient {
            id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            noise_pub: "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY".into(),
        };
        let unlisted = ServiceClient {
            id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            noise_pub: "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI".into(),
        };
        phones.add_phone_for_test(&paired.id, &paired.noise_pub);
        let gate = PhoneGate::new();
        let router = phone_router_with_services(
            host.clone(),
            phones.clone(),
            gate.clone(),
            WsOptions::default(),
            PhoneServices {
                assets: Some(assets.clone()),
                uploads: Some(uploads.clone()),
                speech: Some(speech),
            },
        );
        let (tx, rx) = mpsc::channel(32);
        let server_task = tokio::spawn(serve_phones(rx, router));
        PhoneTestHarness {
            _dir: dir,
            streams: tx,
            phones,
            gate,
            assets,
            uploads,
            thread_id,
            paired,
            unlisted,
            server_task,
            host,
        }
    }

    #[tokio::test]
    async fn phone_thread_receives_browser_owner_and_replay_barrier() {
        use goat2_contracts::screen_relay::{
            ScreenRelayEpoch, ScreenRelayTabId, ScreenRelayThreadKey, ScreenTabController,
            ScreenTabEventKind, ScreenTabRef,
        };
        use tokio_tungstenite::tungstenite::Message as WsMsg;
        let h = start_phone_harness(false).await;
        h.host.set_machine(
            serde_json::from_value(json!({"nodeId":"host-env-1", "name":"Host Machine"})).unwrap(),
        );
        let relay = &h.host.inner.screen_relay;
        let seq = relay.attach(
            ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
            Arc::new(|_, _| true),
        );
        let key = ScreenRelayThreadKey::new(format!("goat2-local:{}", h.thread_id)).unwrap();
        let tab = ScreenTabRef {
            thread_id: ThreadId::new(key.as_str()),
            tab_id: ScreenRelayTabId::new("phone-test-tab").unwrap(),
            generation: 1,
        };
        assert!(relay.event_with_metadata(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Agent),
            Some(("Example", "https://example.test/"))
        ));
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        h.streams
            .send((peer_io(Vec::new(), server_io), h.paired.clone()))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), client_io)
                .await
                .unwrap();
        ws.send(WsMsg::Text(
            json!({"type":"subscribe_thread", "subId":"s", "threadId":h.thread_id})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let mut owner = None;
        let received = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let message = ws.next().await.unwrap().unwrap();
                let WsMsg::Text(text) = message else { continue };
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "browser_tab_owner" {
                    owner = Some(value);
                } else if value["type"] == "browser_tab_owners_caught_up" {
                    return value;
                }
            }
        })
        .await;
        assert!(
            received.is_ok(),
            "phone subscription must replay browser owner and barrier"
        );
        let owner = owner.unwrap();
        assert_eq!(owner["owner"], "agent");
        assert_eq!(owner["title"], "Example");
        assert_eq!(owner["url"], "https://example.test/");
        assert_eq!(received.unwrap()["ownerEpoch"], relay.owner_epoch());
        assert!(relay.event_with_metadata(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Human),
            Some(("private", "https://private.test/"))
        ));
        let person = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let message = ws.next().await.unwrap().unwrap();
                let WsMsg::Text(text) = message else { continue };
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "browser_tab_owner" {
                    return value;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(person["owner"], "person");
        assert!(person.get("title").is_none());
        assert!(person.get("url").is_none());
    }

    #[tokio::test]
    async fn phone_router_serves_assets_uploads_voice_and_speech_and_enforces_auth_and_gate() {
        let h = start_phone_harness(true).await;

        // 1. Assets: GET / HEAD valid token -> 200, traversal / unknown token -> 400 / 404.
        let png_bytes = b"\x89PNG\r\n\x1a\nphone-asset-body";
        h.assets
            .put_thread_blob(&h.thread_id, "img-1", "image/png", png_bytes)
            .unwrap();
        let minted = h
            .assets
            .mint(AssetSource::ThreadBlob {
                thread_id: h.thread_id.clone(),
                attachment_id: "img-1".into(),
            })
            .unwrap();
        let (status, _, body) =
            send_raw_http(&h.streams, &h.paired, "GET", &minted.relative_url, &[], &[]).await;
        assert_eq!(status, 200);
        assert_eq!(body, png_bytes);

        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "HEAD",
            &minted.relative_url,
            &[],
            &[],
        )
        .await;
        assert_eq!(status, 200);
        assert!(body.is_empty());

        let token = minted
            .relative_url
            .split('/')
            .nth(3)
            .expect("asset token in relative url");
        let (status, _, _) = send_raw_http(
            &h.streams,
            &h.paired,
            "GET",
            &format!("/api/assets/{token}/%2e%2e%2fsecret.txt"),
            &[],
            &[],
        )
        .await;
        assert_eq!(
            status, 400,
            "encoded traversal in asset name must fail closed"
        );

        let (status, _, _) = send_raw_http(
            &h.streams,
            &h.paired,
            "GET",
            "/api/assets/unknown-token/file.png",
            &[],
            &[],
        )
        .await;
        assert_eq!(status, 404);

        // 2. Attachment uploads: PUT and POST valid token -> 200 ChatAttachment JSON; invalid -> 404.
        let upload_payload = b"\x89PNG\r\n\x1a\nupload-put-bytes";
        let upload_req = AttachmentUploadRequest::Image {
            name: "shot.png".into(),
            mime_type: AttachmentImageMimeType::Png,
            size_bytes: upload_payload.len() as u64,
        };
        let upload_url_put = h
            .uploads
            .create(Some(&h.thread_id), "req-put-1", upload_req.clone())
            .unwrap();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "PUT",
            &upload_url_put.relative_url,
            &[],
            upload_payload,
        )
        .await;
        assert_eq!(status, 200);
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["id"], upload_url_put.attachment_id);
        assert_eq!(parsed["mimeType"], "image/png");

        let upload_url_post = h
            .uploads
            .create(Some(&h.thread_id), "req-post-1", upload_req)
            .unwrap();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            &upload_url_post.relative_url,
            &[],
            upload_payload,
        )
        .await;
        assert_eq!(status, 200);
        let parsed_post: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed_post["id"], upload_url_post.attachment_id);

        let (status, _, _) = send_raw_http(
            &h.streams,
            &h.paired,
            "PUT",
            "/api/attachments/upload/invalid-token",
            &[],
            b"abc",
        )
        .await;
        assert_eq!(status, 404);

        // 3. Voice prewarm & transcribe (200 on valid WAV, 400 on bad base64/WAV/odd PCM16, 413 on oversize).
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_PREWARM_PATH,
            &[("Content-Type", "application/json")],
            b"{}",
        )
        .await;
        assert_eq!(status, 200);
        let prewarm_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(prewarm_json["ok"], true);

        let wav = make_test_wav(24_000, &[1, 0, 2, 0, 3, 0, 4, 0]);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&wav);
        let req_body = serde_json::to_vec(&json!({
            "audioBase64": b64,
            "mimeType": "audio/wav",
            "sampleRateHz": 24_000,
            "durationMs": 100,
            "locale": "en-US"
        }))
        .unwrap();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_TRANSCRIBE_PATH,
            &[("Content-Type", "application/json")],
            &req_body,
        )
        .await;
        assert_eq!(status, 200);
        let transcribe_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(transcribe_json["text"], "ok:8@24000");

        // Bad base64 -> 400 JSON with message
        let bad_b64 = serde_json::to_vec(&json!({ "audioBase64": "%%%not-base64%%%" })).unwrap();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_TRANSCRIBE_PATH,
            &[("Content-Type", "application/json")],
            &bad_b64,
        )
        .await;
        assert_eq!(status, 400);
        let err_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(err_json["message"].as_str().is_some_and(|m| !m.is_empty()));

        // Odd-byte PCM16 WAV -> 400 JSON with message
        let odd_wav = make_test_wav(16_000, &[1, 2, 3]);
        let odd_req = serde_json::to_vec(&json!({
            "audioBase64": base64::engine::general_purpose::STANDARD.encode(&odd_wav),
        }))
        .unwrap();
        let (status, _, _) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_TRANSCRIBE_PATH,
            &[("Content-Type", "application/json")],
            &odd_req,
        )
        .await;
        assert_eq!(status, 400);

        // Oversized Content-Length -> 413 JSON with message
        let huge_len = (VOICE_TRANSCRIBE_MAX_BODY_BYTES + 1).to_string();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_TRANSCRIBE_PATH,
            &[
                ("Content-Type", "application/json"),
                ("Content-Length", &huge_len),
            ],
            b"{}",
        )
        .await;
        assert_eq!(status, 413);
        let too_large_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            too_large_json["message"]
                .as_str()
                .is_some_and(|m| !m.is_empty())
        );

        // 4. Speech WS relay: invalid session_id -> 400; valid -> WS upgrade without ui_token!
        let (status, _, _) = send_raw_http(
            &h.streams,
            &h.paired,
            "GET",
            "/ws/speech/bad%20id!",
            &[
                ("Connection", "Upgrade"),
                ("Upgrade", "websocket"),
                ("Sec-WebSocket-Version", "13"),
                ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ],
            &[],
        )
        .await;
        assert_eq!(status, 400);

        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        h.streams
            .send((peer_io(Vec::new(), server_io), h.paired.clone()))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async("ws://pen.invalid/ws/speech/sess-phone-1", client_io)
                .await
                .expect("paired phone must upgrade /ws/speech without ui_token");
        ws.send(tokio_tungstenite::tungstenite::Message::Text(
            json!({"type": "start", "sampleRateHz": 16_000})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let ready_msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("ready within 5s")
            .expect("ws frame")
            .unwrap();
        let ready_evt: SpeechServerEvent =
            serde_json::from_str(ready_msg.to_text().unwrap()).unwrap();
        assert!(matches!(ready_evt, SpeechServerEvent::Ready { .. }));
        ws.send(tokio_tungstenite::tungstenite::Message::Binary(
            vec![1, 0, 2, 0].into(),
        ))
        .await
        .unwrap();
        ws.send(tokio_tungstenite::tungstenite::Message::Text(
            json!({"type": "finish"}).to_string().into(),
        ))
        .await
        .unwrap();
        let mut saw_final = false;
        while let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(5), ws.next()).await
        {
            if let Ok(text) = msg.to_text()
                && let Ok(SpeechServerEvent::Final { text, .. }) = serde_json::from_str(text)
            {
                assert_eq!(text, "ok:4@16000");
                saw_final = true;
                break;
            }
        }
        assert!(saw_final, "expected Final event over phone /ws/speech");

        // 5. Unlisted phone -> 403 Forbidden on ALL routes (even with Authorization: Bearer secret-ui-token!)
        let auth_hdr = [("Authorization", "Bearer secret-ui-token")];
        for (method, path) in [
            ("GET", PHONE_WS_PATH),
            ("GET", minted.relative_url.as_str()),
            ("PUT", upload_url_put.relative_url.as_str()),
            ("POST", PHONE_VOICE_PREWARM_PATH),
            ("POST", PHONE_VOICE_TRANSCRIBE_PATH),
            ("GET", "/ws/speech/sess-unlisted"),
        ] {
            let (status, _, _) =
                send_raw_http(&h.streams, &h.unlisted, method, path, &auth_hdr, &[]).await;
            assert_eq!(
                status, 403,
                "unlisted phone must get 403 on {method} {path}"
            );
        }

        // 6. Revoked phone -> 403 Forbidden on ALL routes.
        h.phones
            .remove(std::slice::from_ref(&h.paired.id))
            .await
            .unwrap();
        for (method, path) in [
            ("GET", PHONE_WS_PATH),
            ("GET", minted.relative_url.as_str()),
            ("PUT", upload_url_put.relative_url.as_str()),
            ("POST", PHONE_VOICE_PREWARM_PATH),
            ("POST", PHONE_VOICE_TRANSCRIBE_PATH),
            ("GET", "/ws/speech/sess-revoked"),
        ] {
            let (status, _, _) = send_raw_http(&h.streams, &h.paired, method, path, &[], &[]).await;
            assert_eq!(status, 403, "revoked phone must get 403 on {method} {path}");
        }

        // 7. Closed PhoneGate -> 503 Service Unavailable on ALL routes.
        h.phones
            .add_phone_for_test(&h.paired.id, &h.paired.noise_pub);
        h.gate.close_all();
        for (method, path) in [
            ("GET", PHONE_WS_PATH),
            ("GET", minted.relative_url.as_str()),
            ("PUT", upload_url_put.relative_url.as_str()),
            ("POST", PHONE_VOICE_PREWARM_PATH),
            ("POST", PHONE_VOICE_TRANSCRIBE_PATH),
            ("GET", "/ws/speech/sess-closed"),
        ] {
            let (status, _, _) = send_raw_http(&h.streams, &h.paired, method, path, &[], &[]).await;
            assert_eq!(
                status, 503,
                "closed gate must return 503 on {method} {path}"
            );
        }
    }

    #[tokio::test]
    async fn phone_voice_routes_return_503_json_when_backend_unattached() {
        let h = start_phone_harness(false).await;
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_PREWARM_PATH,
            &[("Content-Type", "application/json")],
            b"{}",
        )
        .await;
        assert_eq!(status, 503);
        let prewarm: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            prewarm["message"],
            "Speech transcription backend is not available."
        );

        let wav = make_test_wav(16_000, &[1, 0, 2, 0]);
        let req = serde_json::to_vec(&json!({
            "audioBase64": base64::engine::general_purpose::STANDARD.encode(&wav),
        }))
        .unwrap();
        let (status, _, body) = send_raw_http(
            &h.streams,
            &h.paired,
            "POST",
            PHONE_VOICE_TRANSCRIBE_PATH,
            &[("Content-Type", "application/json")],
            &req,
        )
        .await;
        assert_eq!(status, 503);
        let transcribe: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            transcribe["message"],
            "Speech transcription backend is not available."
        );
    }

    #[tokio::test]
    async fn phone_mesh_hello_for_advertises_secret_requests_and_gates_speech_on_attached_backend()
    {
        let h_unattached = start_phone_harness(false).await;
        let unattached_speech =
            SpeechService::new(h_unattached._dir.path().to_path_buf(), "t".into());
        let hello_unattached = phone_mesh_hello_for(&PhoneServices {
            assets: Some(h_unattached.assets.clone()),
            uploads: Some(h_unattached.uploads.clone()),
            speech: Some(unattached_speech),
        });
        assert!(
            hello_unattached
                .capabilities
                .contains(&"secret_requests".to_owned()),
            "paired phones must advertise secret_requests"
        );
        assert!(
            hello_unattached
                .capabilities
                .contains(&"computer_use_stop".to_owned()),
            "paired phones must advertise computer_use_stop"
        );
        assert!(
            hello_unattached
                .capabilities
                .contains(&"host_memory".to_owned()),
            "paired phones must advertise host_memory"
        );
        assert!(
            hello_unattached
                .capabilities
                .contains(&"usage_ledger".to_owned()),
            "paired phones must advertise usage_ledger"
        );
        assert!(
            hello_unattached
                .capabilities
                .contains(&"http_tunnel".to_owned())
        );
        assert!(
            hello_unattached
                .capabilities
                .contains(&"attachments".to_owned())
        );
        assert!(
            !hello_unattached.capabilities.contains(&"speech".to_owned()),
            "speech capability must not be advertised when backend is unattached"
        );

        let attached_speech = SpeechService::with_components(
            h_unattached._dir.path().to_path_buf(),
            "t".into(),
            Arc::new(crate::speech::LocalRelaySpeechBackend),
            AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
        );
        let hello_attached = phone_mesh_hello_for(&PhoneServices {
            assets: Some(h_unattached.assets.clone()),
            uploads: Some(h_unattached.uploads.clone()),
            speech: Some(attached_speech),
        });
        assert!(
            hello_attached
                .capabilities
                .contains(&"secret_requests".to_owned())
        );
        assert!(hello_attached.capabilities.contains(&"speech".to_owned()));
    }
}
