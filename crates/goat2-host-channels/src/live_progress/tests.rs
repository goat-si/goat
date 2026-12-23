//! The driver under a paused clock, and the events the other test files share.

use std::sync::atomic::{AtomicBool, AtomicUsize};

use goat2_contracts::{LogLine, TurnItem};
use serde_json::{Value, json};

use super::*;

pub(super) fn line(seq: u64, event: Value) -> ThreadLive {
    let mut line = json!({"at": "2026-12-22T10:00:00Z", "seq": seq, "v": 1});
    line.as_object_mut()
        .unwrap()
        .extend(event.as_object().unwrap().clone());
    let line: LogLine = serde_json::from_value(line).expect("log line");
    ThreadLive::Line(Arc::new(line))
}

pub(super) fn item(id: &str, status: &str, body: Value) -> Value {
    let mut item = json!({
        "id": id, "threadId": "thr_1", "ordinal": 1, "status": status,
        "updatedAt": "2026-12-22T10:00:00Z",
    });
    item.as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    item
}

pub(super) fn started(id: &str, status: &str, body: Value) -> ThreadLive {
    let item: TurnItem = serde_json::from_value(item(id, status, body)).expect("turn item");
    ThreadLive::ItemStarted(Arc::new(item))
}

pub(super) fn text(id: &str, kind: &str) -> ThreadLive {
    ThreadLive::Text {
        item_id: goat2_contracts::ItemId::new(id),
        stream: 1,
        offset: 0,
        stream_kind: serde_json::from_value(json!(kind)).unwrap(),
        text: "CANARY".into(),
    }
}

pub(super) fn opened(seq: u64, request: &str) -> ThreadLive {
    line(
        seq,
        json!({"type": "request.opened", "requestId": request, "runId": "r", "itemId": null,
               "kind": "approval", "summary": "CANARY"}),
    )
}

pub(super) fn resolved(seq: u64, request: &str) -> ThreadLive {
    line(
        seq,
        json!({"type": "request.resolved", "requestId": request, "outcome": "approved"}),
    )
}

pub(super) fn finished(seq: u64) -> ThreadLive {
    line(
        seq,
        json!({"type": "run.finished", "runId": "r", "outcome": "completed"}),
    )
}

pub(super) fn answer(seq: u64, kind: &str) -> ThreadLive {
    line(
        seq,
        json!({"type": "user.notified", "runId": "r", "kind": kind, "text": "Done"}),
    )
}

struct Host {
    events: broadcast::Sender<ThreadLive>,
    busy: AtomicBool,
    allowed: AtomicBool,
    reply: Mutex<ReplyState>,
}

impl Host {
    fn new(busy: bool) -> Arc<Self> {
        Arc::new(Self {
            events: broadcast::channel(8).0,
            busy: AtomicBool::new(busy),
            allowed: AtomicBool::new(true),
            reply: Mutex::default(),
        })
    }
    fn emit(&self, event: ThreadLive) {
        let _ = self.events.send(event);
    }
    fn set_busy(&self, busy: bool) {
        self.busy.store(busy, Ordering::SeqCst);
    }
    fn set_reply(&self, reply: ReplyState) {
        *self.reply.lock().unwrap() = reply;
    }
}

#[async_trait]
impl LiveSource for Host {
    async fn watch(&self, _: &ThreadId) -> Option<broadcast::Receiver<ThreadLive>> {
        Some(self.events.subscribe())
    }
    async fn busy(&self, _: &ThreadId) -> bool {
        self.busy.load(Ordering::SeqCst)
    }
    fn output_ok(&self, _: &ThreadId) -> bool {
        self.allowed.load(Ordering::SeqCst)
    }
    fn reply_state(&self, _: &ThreadId, _: u64) -> ReplyState {
        *self.reply.lock().unwrap()
    }
}

/// A chat that writes down every call.
#[derive(Default)]
struct Chat {
    calls: Mutex<Vec<String>>,
    typing: Mutex<Option<Outcome>>,
    /// How long a post takes.
    slow: Duration,
    /// So many deletes are asked to wait.
    refuse_deletes: AtomicUsize,
    inactive: AtomicBool,
    deletes: Mutex<Vec<String>>,
    answered: AtomicBool,
}

impl Chat {
    fn log(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
    /// The message calls so far.
    fn writes(&self) -> Vec<String> {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|c| *c != "typing").cloned().collect()
    }
    fn typed(&self) -> usize {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|c| *c == "typing").count()
    }
}

#[async_trait]
impl LiveTransport for Chat {
    fn cadence(&self) -> Cadence {
        Cadence {
            typing: Duration::from_secs(4),
            typing_with_message: true,
            first_message: Duration::from_secs(1),
            edit: Duration::from_millis(1500),
        }
    }
    fn set_active(&self, active: bool) {
        self.inactive.store(!active, Ordering::SeqCst);
    }
    fn shows_progress(&self, _: &LiveHandle) -> bool {
        !self.answered.load(Ordering::SeqCst)
    }
    async fn send_typing(&self) -> Outcome {
        self.log("typing".into());
        self.typing
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(Outcome::Done(()))
    }
    async fn post_or_stream(&self, text: &str) -> Outcome<LiveHandle> {
        tokio::time::sleep(self.slow).await;
        self.log(format!("post {text}"));
        Outcome::Done(LiveHandle("7".into()))
    }
    async fn edit_or_delete(&self, handle: &LiveHandle, change: LiveChange) -> Outcome {
        if change == LiveChange::Delete {
            let active = !self.inactive.load(Ordering::SeqCst);
            let delete = format!("delete {} active: {active}", handle.0);
            self.deletes.lock().unwrap().push(delete);
            let left = self.refuse_deletes.load(Ordering::SeqCst);
            if left > 0 {
                self.refuse_deletes.store(left - 1, Ordering::SeqCst);
                return Outcome::RetryAfter(Duration::from_secs(1));
            }
        }
        self.log(match change {
            LiveChange::Edit(text) => format!("edit {} {text}", handle.0),
            LiveChange::Close(text) => format!("close {} {text}", handle.0),
            LiveChange::Delete => format!("delete {}", handle.0),
        });
        Outcome::Done(())
    }
}

fn follow(live: &Arc<LiveProgress>, thread: &str, host: &Arc<Host>, chat: &Arc<Chat>) -> u64 {
    let id = live.next_id();
    assert!(live.follow(
        id,
        Follow {
            thread: ThreadId::new(thread),
            platform: "test",
            connection: "c1".into(),
            channel: "chat".into(),
            since_ms: 0,
            lang: Lang::En,
            detail: Detail::Steps,
            source: host.clone(),
            transport: chat.clone(),
        },
    ));
    id
}

fn live() -> Arc<LiveProgress> {
    Arc::new(LiveProgress::with(Ledger::default(), true))
}

pub(super) async fn pass(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

#[tokio::test(start_paused = true)]
async fn a_run_shows_its_phases_and_leaves_after_its_answer() {
    let (live, host, chat) = (live(), Host::new(true), Arc::new(Chat::default()));
    follow(&live, "thr_1", &host, &chat);
    pass(1100).await;
    assert_eq!(chat.writes(), ["post Working…"]);
    let secret = json!({"type":"command_execution","input":"cargo test CANARY","output":"CANARY"});
    host.emit(started("i1", "running", secret));
    host.emit(text("r1", "reasoning_text"));
    pass(3000).await;
    assert_eq!(chat.writes()[1..], ["edit 7 Running tests…"]);

    // The finish line, then the answer, then the outbox, as the host does it.
    host.set_busy(false);
    host.emit(finished(5));
    pass(500).await;
    host.emit(answer(6, "result"));
    pass(500).await;
    host.set_reply(ReplyState::Pending);
    live.outbox_read(&ThreadId::new("thr_1"), 6);
    pass(20_000).await;
    assert_eq!(chat.writes().len(), 2, "{:?}", chat.writes());
    host.set_reply(ReplyState::Delivered);
    pass(500).await;
    assert_eq!(chat.writes()[2..], ["delete 7"]);
    let registry = live.lock();
    assert!(registry.tasks.is_empty() && registry.by_thread.is_empty());
    drop(registry);
    assert!(!format!("{:?}", chat.writes()).contains("CANARY"));
}

/// The first of two queued messages is answered: its position says nothing about the second answer.
#[tokio::test(start_paused = true)]
async fn an_earlier_runs_answer_does_not_end_the_wait_for_the_next_one() {
    let (live, host, chat) = (live(), Host::new(true), Arc::new(Chat::default()));
    follow(&live, "thr_1", &host, &chat);
    pass(1100).await;
    host.emit(finished(5));
    host.emit(answer(6, "result"));
    live.outbox_read(&ThreadId::new("thr_1"), 6);
    host.set_reply(ReplyState::Delivered);
    pass(3000).await;
    host.set_busy(false);
    host.emit(finished(9));
    pass(1000).await;
    assert_eq!(chat.writes(), ["post Working…"]);
    host.emit(answer(10, "result"));
    live.outbox_read(&ThreadId::new("thr_1"), 10);
    pass(500).await;
    assert_eq!(chat.writes()[1..], ["delete 7"]);
}

/// The message joins a run that already goes on, or waits behind one: no start line arrives.
#[tokio::test(start_paused = true)]
async fn a_message_joining_or_queued_behind_a_run_follows_the_thread() {
    let (live, host, chat) = (live(), Host::new(true), Arc::new(Chat::default()));
    follow(&live, "thr_1", &host, &chat);
    pass(1100).await;
    // The earlier run ends while this message is queued.
    host.emit(finished(5));
    pass(30_000).await;
    assert_eq!(chat.writes(), ["post Working…"]);
    host.set_busy(false);
    pass(10_000).await;
    assert_eq!(chat.writes()[1..], ["delete 7"]);
}

#[tokio::test(start_paused = true)]
async fn lost_events_and_a_lost_finish_line_do_not_leave_the_message_behind() {
    let (live, host, chat) = (live(), Host::new(true), Arc::new(Chat::default()));
    follow(&live, "thr_1", &host, &chat);
    pass(1100).await;
    for n in 0..64 {
        host.emit(started(
            &format!("i{n}"),
            "running",
            json!({"type":"web_search"}),
        ));
    }
    host.set_busy(false);
    pass(10_000).await;
    assert_eq!(chat.writes().last().map(String::as_str), Some("delete 7"));
}

#[tokio::test(start_paused = true)]
async fn a_newer_message_takes_over_and_stop_writes_the_last_text() {
    let (live, host) = (live(), Host::new(true));
    let (first, second) = (Arc::new(Chat::default()), Arc::new(Chat::default()));
    follow(&live, "thr_1", &host, &first);
    pass(1100).await;
    let id = follow(&live, "thr_1", &host, &second);
    pass(1100).await;
    assert_eq!(first.writes(), ["post Working…", "delete 7"]);

    live.stopping(id);
    host.emit(started("i1", "running", json!({"type":"web_search"})));
    host.set_busy(false);
    host.emit(finished(5));
    pass(10_000).await;
    assert_eq!(second.writes(), ["post Working…"]);
    live.stopped(id, true);
    pass(10_000).await;
    assert_eq!(second.writes()[1..], ["close 7 Stopped."]);
}

#[tokio::test(start_paused = true)]
async fn nothing_from_the_thread_is_written_once_the_host_forbids_it() {
    let (live, host, chat) = (live(), Host::new(true), Arc::new(Chat::default()));
    follow(&live, "thr_1", &host, &chat);
    pass(1100).await;
    host.allowed.store(false, Ordering::SeqCst);
    let plan = json!({"type":"todo_list","planId":"p","steps":[{"id":"1","text":"CANARY","status":"running"}]});
    host.emit(started("p1", "running", plan));
    pass(5000).await;
    assert_eq!(chat.writes(), ["post Working…"]);
}

/// F1 and F3: a rejected token backs off, stops after ten tries, and never takes the message.
#[tokio::test(start_paused = true)]
async fn a_rejected_token_ends_typing_for_every_chat_of_the_connection() {
    let (live, host) = (live(), Host::new(true));
    let rejecting = || {
        Arc::new(Chat {
            typing: Mutex::new(Some(Outcome::AuthRejected)),
            ..Chat::default()
        })
    };
    let (one, two) = (rejecting(), rejecting());
    follow(&live, "thr_1", &host, &one);
    pass(3_600_000).await;
    let tries = one.typed();
    assert!(tries <= 10, "{tries}");
    assert_eq!(one.writes()[0], "post Working…");
    assert!(!one.writes().iter().any(|w| w.starts_with("delete")));

    live.registry.lock().unwrap().breakers["c1"]
        .lock()
        .unwrap()
        .record(&Outcome::AuthRejected, Instant::now());
    follow(&live, "thr_2", &host, &two);
    pass(100).await;
    assert_eq!(two.typed(), 0);
    live.forget_failures("c1");
    follow(&live, "thr_3", &host, &two);
    pass(100).await;
    assert_eq!(two.typed(), 1);
}

#[test]
fn the_breaker_doubles_and_suspends() {
    let (mut breaker, mut now) = (Breaker::default(), Instant::now());
    let mut waits = Vec::new();
    for _ in 0..10 {
        breaker.record(&Outcome::AuthRejected, now);
        let wait = breaker.hold(now).unwrap();
        waits.push(wait.as_secs());
        now += wait;
    }
    assert_eq!(waits, [1, 2, 4, 8, 16, 32, 64, 128, 256, 300]);
    assert!(breaker.suspended() && breaker.hold(now + LIVE_MAX).is_some());
    let mut breaker = Breaker::default();
    breaker.record(&Outcome::HopUnavailable, now);
    assert!(
        breaker.hold(now).is_none(),
        "GOAT's own trouble is not the bot's"
    );
}

/// F8, and a post still in flight at shutdown.
#[tokio::test(start_paused = true)]
async fn a_message_left_by_an_earlier_process_is_deleted_once() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(true);
    let first = Arc::new(LiveProgress::open(dir.path()));
    let slow = Arc::new(Chat {
        slow: Duration::from_secs(1),
        ..Chat::default()
    });
    follow(&first, "thr_1", &host, &slow);
    pass(1500).await;
    first.shutdown().await;
    assert_eq!(slow.writes(), ["post Working…"]);
    assert!(!first.follow(9, sample(&host, &slow)), "closed");

    let next = Arc::new(LiveProgress::open(dir.path()));
    let own = Arc::new(Chat::default());
    let swept = Arc::new(Chat::default());
    let sweep = |connection: &str| {
        let swept = swept.clone();
        next.sweep(
            "test",
            connection,
            crate::unified_manager::now_ms(),
            move |chat| {
                assert_eq!(chat, "chat");
                swept.clone()
            },
        );
    };
    sweep("c2");
    sweep("c1");
    sweep("c1");
    pass(1000).await;
    assert_eq!(swept.writes(), ["delete 7"]);
    follow(&next, "thr_2", &host, &own);
    pass(1100).await;
    next.forget_failures("c1");
    sweep("c1");
    pass(1000).await;
    assert_eq!(swept.writes().len(), 1, "a live message is not swept");
}

fn sample(host: &Arc<Host>, chat: &Arc<Chat>) -> Follow {
    Follow {
        thread: ThreadId::new("thr_9"),
        platform: "test",
        connection: "c1".into(),
        channel: "chat".into(),
        since_ms: 0,
        lang: Lang::En,
        detail: Detail::Steps,
        source: host.clone(),
        transport: chat.clone(),
    }
}

#[tokio::test(start_paused = true)]
async fn a_stopping_connection_takes_its_messages_along() {
    let (live, host, chat) = (live(), Host::new(true), Arc::new(Chat::default()));
    follow(&live, "thr_1", &host, &chat);
    pass(1100).await;
    live.leave_connection("c2").await;
    assert_eq!(chat.writes().len(), 1);
    live.leave_connection("c1").await;
    assert_eq!(chat.writes()[1..], ["delete 7"]);
}

#[tokio::test(start_paused = true)]
async fn the_switch_keeps_typing_and_the_fixed_message() {
    let live = Arc::new(LiveProgress::with(Ledger::default(), false));
    let (host, chat) = (Host::new(true), Arc::new(Chat::default()));
    follow(&live, "thr_1", &host, &chat);
    pass(200_000).await;
    host.emit(started("i1", "running", json!({"type":"web_search"})));
    pass(10_000).await;
    assert_eq!(chat.writes(), ["post Working…"]);
    assert!(chat.typed() > 10);
    host.set_busy(false);
    pass(10_000).await;
    assert_eq!(chat.writes()[1..], ["delete 7"]);
}

/// What a message was when it was told to leave does not change while its delete is retried.
#[tokio::test(start_paused = true)]
async fn a_retried_delete_keeps_the_end_of_the_run() {
    let (live, host) = (live(), Host::new(true));
    let chat = Arc::new(Chat {
        refuse_deletes: AtomicUsize::new(2),
        ..Chat::default()
    });
    follow(&live, "thr_1", &host, &chat);
    pass(1100).await;
    host.set_busy(false);
    pass(30_000).await;
    let deletes = ["delete 7 active: false"; 3];
    assert_eq!(chat.deletes.lock().unwrap()[..], deletes);

    // Superseded while the run goes on.
    let host = Host::new(true);
    let chat = Arc::new(Chat {
        refuse_deletes: AtomicUsize::new(1),
        ..Chat::default()
    });
    follow(&live, "thr_2", &host, &chat);
    pass(1100).await;
    live.leave_connection("c1").await;
    pass(30_000).await;
    let deletes = ["delete 7 active: true"; 2];
    assert_eq!(chat.deletes.lock().unwrap()[..], deletes);
}

/// An answer can take the message between its post and its record.
#[tokio::test(start_paused = true)]
async fn a_message_an_answer_took_is_not_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let live = Arc::new(LiveProgress::open(dir.path()));
    let (host, chat) = (Host::new(true), Arc::new(Chat::default()));
    chat.answered.store(true, Ordering::SeqCst);
    follow(&live, "thr_1", &host, &chat);
    pass(1100).await;
    assert_eq!(chat.writes(), ["post Working…"]);
    let now = crate::unified_manager::now_ms();
    assert!(live.ledger.of("test", "c1", now).is_empty());
}

/// Both connection modes share everything but the hop.
#[test]
fn only_the_hops_know_the_connection_mode() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/live_progress");
    let (mut seen, mut hops) = (0, 0);
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if name.ends_with("tests.rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        seen += 1;
        // The hop, and one file per platform with a hop of its own (`hop_<platform>.rs`).
        if name == "hop.rs" || name.starts_with("hop_") {
            let lines = source.lines().count();
            let most = if name == "hop.rs" { 150 } else { 120 };
            assert!(lines <= most, "{name} has {lines} lines");
            hops += 1;
            continue;
        }
        for word in [
            "ChannelConnectionMode",
            "OAuthManaged",
            "Byob",
            "BridgeHttpClient",
        ] {
            assert!(!source.contains(word), "{name} names {word}");
        }
    }
    assert!(seen >= 8 && hops >= 2, "{seen} files, {hops} hops");
}
