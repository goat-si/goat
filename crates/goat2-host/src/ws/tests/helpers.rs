use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{
    api::{
        BotProfile, CardUpdate, Command, CommandReply, CommandValue, Reason, StreamingItem,
        ThreadLive, WsHost, command_error,
    },
    store::{LaneAStore, ThreadStore},
};
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    CardCursor, EngineConfig, FollowUpMode, ItemId, LogEvent, MachineRef, ThreadChanged,
    ThreadCreated, ThreadId, ThreadKind, TurnItem,
};
use goat2_mesh::remote::RemoteCards;
use serde_json::{Value, json};
use tokio::{
    net::TcpStream,
    sync::{broadcast, mpsc},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message as ClientMessage};

use crate::ws::*;

pub(super) fn test_selection() -> goat2_contracts::ModelSelection {
    goat2_contracts::ModelSelection {
        instance_id: "codex".into(),
        model: "m".into(),
        options: None,
    }
}

pub(super) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub(super) type OnWatch = std::sync::Mutex<Option<Box<dyn FnOnce(&Fake) + Send>>>;
pub(super) struct Fake {
    pub(super) store: Arc<LaneAStore>,
    pub(super) cards: broadcast::Sender<CardUpdate>,
    pub(super) lines: broadcast::Sender<ThreadLive>,
    pub(super) inject_line: std::sync::atomic::AtomicBool,
    pub(super) stalled_ms: std::sync::atomic::AtomicU64,
    pub(super) terminals: Option<Arc<crate::terminal::TerminalService>>,
    pub(super) cursor: Arc<crate::cursor::CursorHub>,
    /// Calls of [WsHost::cards_caught_up].
    pub(super) caught_up: std::sync::atomic::AtomicUsize,
    pub(super) caught_up_signal: tokio::sync::Notify,
    /// The providers list; refresh_providers publishes on it and answers at once.
    pub(super) providers: tokio::sync::watch::Sender<crate::providers::ProviderList>,
    /// What [WsHost::running_items] answers, in order; [WsHost::item_is_running] checks it.
    pub(super) running: std::sync::Mutex<Vec<Arc<TurnItem>>>,
    /// Streams [WsHost::live_streams] answers as ended (every other one is live).
    pub(super) ended_streams: std::sync::Mutex<HashSet<u64>>,
    /// Run once right after [WsHost::watch_thread] subscribes (before the replay reads).
    pub(super) on_watch: OnWatch,
    /// What [WsHost::remote_cards] answers (R-D).
    pub(super) remote: std::sync::Mutex<Option<Arc<RemoteCards>>>,
    /// The inbox list; served by [WsHost::watch_inbox] only while `serves_inbox` is set.
    pub(super) inbox: tokio::sync::watch::Sender<crate::core::inbox_feed::InboxState>,
    pub(super) serves_inbox: std::sync::atomic::AtomicBool,
    /// This fake host's own overflow trigger (never shared with another test's host).
    pub(super) overflow: Arc<OverflowTrigger>,
    /// The attention log, its newest sequence and the newest sequence a page returned; served by
    /// [WsHost::watch_attention] only while `serves_attention` is set.
    pub(super) attention: std::sync::Mutex<Vec<goat2_contracts::ChannelAttentionEvent>>,
    pub(super) attention_seq: tokio::sync::watch::Sender<u64>,
    pub(super) attention_served: std::sync::atomic::AtomicU64,
    pub(super) serves_attention: std::sync::atomic::AtomicBool,
    /// [WsHost::attention_after] fails (an unreadable event store in the real host).
    pub(super) attention_fails: std::sync::atomic::AtomicBool,
    /// Lost ranges (inclusive) the store recorded, oldest first, as P2-E's store keeps them,
    /// and how many pages were read.
    pub(super) attention_lost: std::sync::Mutex<Vec<(u64, u64)>>,
    pub(super) attention_reads: std::sync::atomic::AtomicUsize,
    /// Non-zero: stop_thread answers a thread id of this many bytes starting with
    /// [ANSWER_MARK] (C5-28 frame cap tests); zero: "t".
    pub(super) answer_bytes: std::sync::atomic::AtomicUsize,
    /// What [WsHost::store] answers instead of `store` while set.
    pub(super) store_override: std::sync::Mutex<Option<Arc<dyn ThreadStore>>>,
    /// The desktop tab relay (P3-S).
    pub(super) screen_relay: Arc<crate::screen::relay::TabRelay>,
    /// What [WsHost::search_index] answers (P5-S `search_threads`).
    pub(super) search: std::sync::Mutex<Option<Arc<crate::search::SearchIndex>>>,
    /// Optional fleet snapshot for `subscribe_fleet` / `subscribe_fleet_summary` tests.
    pub(super) fleet_snapshot:
        std::sync::Mutex<Option<Result<goat2_contracts::FleetSnapshot, String>>>,
    pub(super) host_status_tick: tokio::sync::watch::Sender<u64>,
}
/// The start of the large answers the fake host gives, so a test can tell content in a log.
pub(super) const ANSWER_MARK: &str = "ANSWER-CONTENT-";
#[async_trait]
impl WsHost for Fake {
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
pub(super) fn created() -> ThreadCreated {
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
            provider_instance_id: "codex".into(),
            model_selection: test_selection(),
            runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
    }
}
pub(super) async fn setup() -> (tempfile::TempDir, Arc<Fake>, String) {
    setup_with(None).await
}
pub(super) async fn setup_with(
    terminals: Option<Arc<crate::terminal::TerminalService>>,
) -> (tempfile::TempDir, Arc<Fake>, String) {
    setup_with_pause(terminals, None).await
}
pub(super) async fn setup_with_pause(
    terminals: Option<Arc<crate::terminal::TerminalService>>,
    pause: Option<Arc<WriterPause>>,
) -> (tempfile::TempDir, Arc<Fake>, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    store.create(&ThreadId::from("t"), created()).unwrap();
    let (cards, _) = broadcast::channel(256);
    let (lines, _) = broadcast::channel(256);
    let host = Arc::new(Fake {
        store,
        cards,
        lines,
        inject_line: std::sync::atomic::AtomicBool::new(false),
        stalled_ms: std::sync::atomic::AtomicU64::new(0),
        terminals,
        cursor: crate::cursor::CursorHub::new(),
        caught_up: std::sync::atomic::AtomicUsize::new(0),
        caught_up_signal: tokio::sync::Notify::new(),
        providers: tokio::sync::watch::channel(None).0,
        running: Default::default(),
        ended_streams: Default::default(),
        on_watch: Default::default(),
        remote: Default::default(),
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
    let router = router_paused(host.clone(), WsOptions::default(), pause);
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (dir, host, format!("ws://{addr}/ws"))
}
pub(super) async fn connect(url: &str) -> Socket {
    tokio_tungstenite::connect_async(format!("{url}?token=secret"))
        .await
        .unwrap()
        .0
}
/// [connect] with a 4 KB receive buffer: the socket buffers then hold little of what the host
/// sends a client that stops reading, so a few hundred KB of frames fill the host's queue (a
/// card frame is under 1 KB; autotuned loopback buffers take several MB).
pub(super) async fn connect_slow_reader(url: &str) -> Socket {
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
pub(super) async fn write(ws: &mut Socket, value: Value) {
    ws.send(ClientMessage::Text(value.to_string().into()))
        .await
        .unwrap();
}
/// The next frame other than the host's heartbeat, which is answered and skipped
/// ([super::test_ping]).
pub(super) async fn read(ws: &mut Socket) -> Value {
    loop {
        let frame = read_with_pings(ws).await;
        if !test_ping::answered_ping(ws, &frame).await {
            return frame;
        }
    }
}
/// The next frame, pings included, for the tests of the heartbeat itself.
pub(super) async fn read_with_pings(ws: &mut Socket) -> Value {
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
pub(super) async fn read_by(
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

/// The next frame matching `want` (pings and other frames in between are skipped).
/// The workspace tests wait on the OS watcher and on blocking-pool work, which a loaded
/// `cargo test --workspace` can slow past read's 2 s per frame: one 15 s deadline for the whole wait.
#[cfg(target_os = "linux")]
pub(super) async fn read_ws_until(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
    let end = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut seen = Vec::new();
    loop {
        // Checked before each read: frames that are always ready cannot keep it past the deadline.
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            panic!("no expected workspace frame within 15 s; frames seen: {seen:?}");
        }
        let Ok(msg) = tokio::time::timeout(left, ws.next()).await else {
            panic!("no expected workspace frame within 15 s; frames seen: {seen:?}");
        };
        let msg = msg.unwrap().unwrap();
        let frame: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        if want(&frame) {
            return frame;
        }
        seen.push(frame);
    }
}

/// Frames until one matches, waiting up to 10 s for each: these tests write the store (with
/// fsync) inside the subscribe, which a loaded machine can slow past [read]'s 2 s. Pings are
/// answered as in [read].
pub(super) async fn read_until_slow(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("a frame within 10 s")
            .unwrap()
            .unwrap();
        let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        if !test_ping::answered_ping(ws, &v).await && want(&v) {
            return v;
        }
    }
}

pub(super) async fn read_until(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
    loop {
        let frame = read(ws).await;
        if want(&frame) {
            return frame;
        }
    }
}

pub(super) async fn setup_with_options(
    options: WsOptions,
) -> (tempfile::TempDir, Arc<Fake>, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    setup_on(dir, store, options).await
}

/// [setup_with_options] over a store the caller opened in `dir`.
pub(super) async fn setup_on(
    dir: tempfile::TempDir,
    store: Arc<LaneAStore>,
    options: WsOptions,
) -> (tempfile::TempDir, Arc<Fake>, String) {
    setup_served(dir, store, options, None).await
}

/// [setup] with every connection's socket writer under a test's [WriterPause].
pub(super) async fn setup_paused() -> (tempfile::TempDir, Arc<Fake>, String, Arc<WriterPause>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let pause = Arc::new(WriterPause::default());
    let (dir, host, url) =
        setup_served(dir, store, WsOptions::default(), Some(pause.clone())).await;
    (dir, host, url, pause)
}

pub(super) async fn setup_served(
    dir: tempfile::TempDir,
    store: Arc<LaneAStore>,
    options: WsOptions,
    pause: Option<Arc<WriterPause>>,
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
    let router = router_paused(host.clone(), options, pause);
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (dir, host, format!("ws://{addr}/ws"))
}

pub(super) fn test_bot(bot_id: &str, instructions: Option<String>) -> BotProfile {
    BotProfile {
        bot_id: bot_id.into(),
        name: "bot".into(),
        purpose: "test".into(),
        face: goat2_contracts::BotFace {
            shape: "round".into(),
            color: "blue".into(),
            goat: false,
        },
        role: goat2_contracts::BotRole::Member,
        session_thread_id: "t".into(),
        default_model_selection: test_selection(),
        instructions,
        archived_at: None,
    }
}

pub(super) fn retitle(host: &Fake, id: &str, title: &str) -> goat2_contracts::ThreadCard {
    retitle_in(&host.store, id, title)
}

/// [retitle] on the store alone, for fixture threads.
pub(super) fn retitle_in(store: &LaneAStore, id: &str, title: &str) -> goat2_contracts::ThreadCard {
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

pub(super) fn card_cursor(frame: &Value) -> CardCursor {
    assert_eq!(frame["type"], "cards_caught_up");
    serde_json::from_value(frame["cursor"].clone()).unwrap()
}

pub(super) fn decision(id: &str, context: &str) -> goat2_contracts::DecisionItem {
    goat2_contracts::DecisionItem {
        machine: None,
        id: id.into(),
        source: goat2_contracts::DecisionSource::Decision,
        kind: Some(goat2_contracts::RequestKind::Decision),
        bot_id: None,
        counted: true,
        dock: None,
        from: goat2_contracts::DecisionFrom::default(),
        title: format!("{id}?"),
        context: context.into(),
        options: Vec::new(),
        recommended: None,
        expires_at: None,
        status: goat2_contracts::DecisionStatus::Open,
        answer: None,
        answered_by: None,
        answered_by_label: None,
        created_at: "2026-11-30T00:00:00Z".into(),
        updated_at: "2026-11-30T00:00:00Z".into(),
        human_required: false,
        routed_to: Some(goat2_contracts::DecisionRoute::Person),
        escalation: None,
        pending: None,
        truncated: false,
    }
}

/// Until this router's connections have queued more than `bytes` in all; then that total.
pub(super) async fn queued_past(pause: &WriterPause, bytes: u64) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let queued = pause.queued();
        if queued > bytes {
            return queued;
        }
        assert!(Instant::now() < deadline, "nothing was queued");
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// With the socket writer held, `subscribe` (its subId "s") queues frames, then the same
/// frame replaces it and the new subscription queues its own; the writer resumes. The frames
/// of "s" up to the answer of a command sent after that.
pub(super) async fn frames_of_a_replaced_subscription(
    ws: &mut Socket,
    pause: &WriterPause,
    subscribe: Value,
) -> Vec<Value> {
    pause.hold(true);
    let before = pause.queued();
    write(ws, subscribe.clone()).await;
    let first = queued_past(pause, before).await;
    write(ws, subscribe).await;
    queued_past(pause, first).await;
    pause.hold(false);
    write(
        ws,
        json!({"type":"stop_thread","reqId":"q","clientRequestId":"q","threadId":"t"}),
    )
    .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut frames = Vec::new();
    loop {
        let v = read_by(ws, deadline, || format!("no answer after {frames:?}")).await;
        if v["type"] == "command_result" && v["reqId"] == "q" {
            return frames;
        }
        if v["subId"] == "s" {
            frames.push(v);
        }
    }
}

pub(super) fn types(frames: &[Value]) -> Vec<&str> {
    frames.iter().map(|f| f["type"].as_str().unwrap()).collect()
}

/// The frames of subscription "in" up to the answer of a command sent now.
pub(super) async fn frames_of_in_before_a_command(ws: &mut Socket, req: &str) -> Vec<Value> {
    write(
        ws,
        json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
    )
    .await;
    let mut frames = Vec::new();
    loop {
        let v = read(ws).await;
        if v["type"] == "command_result" && v["reqId"] == req {
            return frames;
        }
        if v["subId"] == "in" {
            frames.push(v);
        }
    }
}
