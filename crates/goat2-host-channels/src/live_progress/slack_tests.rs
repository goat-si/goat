//! Slack conversations through [SlackLive], once per way to Slack: a fake stands behind the Socket Mode transport slot
//! and behind the one-click hop, and what it is asked must be the same.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_contracts::{RuntimeMode, SlackAuthMode};
use goat2_host_api::{StreamingItem, ThreadLive};
use tokio::sync::{broadcast, mpsc};

use super::super::tests::{answer, finished, line, pass, started};
use super::stop::{SlackClick, slack_ts_ms};
use super::*;
use crate::slack::SlackChannelManager;
use crate::slack::conversations::SlackConversationStore;
use crate::slack::lease::InMemoryControlLeaseBackend;
use crate::slack::tools::SlackToolIo;
use crate::slack_agent::live::{SlackLive, SlackLiveState, SlackMessage};
use crate::slack_transport::{SlackTransport, TransportSlot};
use crate::unified_manager::now_ms;
use crate::unified_runtime::{OnAccepted, UnifiedChannelInboundSink, UnifiedInboundMessage};

const CONNECTION: &str = "slack-acme";
const TEAM: &str = "T000000001";
const CHANNEL: &str = "C000000001";
const ROOT: &str = "1700000100.000100";
/// The first message the fake Slack posts.
const POSTED: &str = "1700000900.000000";

/// Slack: it writes down every call, and refuses the kinds a test names.
#[derive(Default)]
struct Slack {
    calls: Mutex<Vec<(String, Value)>>,
    refuse: Mutex<HashSet<(&'static str, &'static str)>>,
    posts: Mutex<u32>,
    /// Calls of this kind reach Slack and never answer.
    hangs: Mutex<Option<&'static str>>,
}

impl Slack {
    fn refuse(&self, kind: &'static str, code: &'static str) {
        self.refuse.lock().unwrap().insert((kind, code));
    }

    fn answer(&self, method: &str, params: Value) -> Result<Value, SlackTransportError> {
        assert_eq!(params["connectionId"], CONNECTION);
        assert_eq!(params["leaseSeq"], 7);
        let kind = match params["mode"].as_str() {
            Some(mode) => mode.to_owned(),
            None => method.trim_start_matches("slack/").to_owned(),
        };
        let named = params.get("username").is_some();
        self.calls.lock().unwrap().push((method.to_owned(), params));
        let refused = {
            let refuse = self.refuse.lock().unwrap();
            let hit = refuse
                .iter()
                .find(|(k, code)| *k == kind && (*code != "missing_scope" || named));
            hit.map(|(_, code)| (*code).to_owned())
        };
        if let Some(slack_error) = refused {
            let message = slack_error.clone();
            if slack_error == "ratelimited" {
                return Err(SlackTransportError::RateLimited {
                    message,
                    retry_after_ms: Some(9000),
                });
            }
            return Err(SlackTransportError::Slack {
                slack_error,
                message,
            });
        }
        Ok(match method {
            "slack/tool_post" => {
                let mut posts = self.posts.lock().unwrap();
                let ts = format!("1700000900.{:06}", *posts);
                *posts += 1;
                json!({"ts": ts})
            }
            "slack/stream_start" => json!({"channelId": CHANNEL, "ts": "1700000800.000000"}),
            _ => json!({}),
        })
    }

    /// The calls as a person would tell them, from the `from`th on.
    fn seen(&self, from: usize) -> Vec<String> {
        let calls = self.calls.lock().unwrap();
        calls[from..].iter().map(|(m, p)| visible(m, p)).collect()
    }

    fn all(&self) -> Vec<String> {
        self.seen(0)
    }

    fn count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    fn last(&self, method: &str) -> Value {
        let calls = self.calls.lock().unwrap();
        let found = calls.iter().rev().find(|(m, _)| m == method);
        found.expect(method).1.clone()
    }
}

fn visible(method: &str, p: &Value) -> String {
    let text = |key: &str| p[key].as_str().unwrap_or_default().to_owned();
    let message = || {
        let stop = if p["blocks"][1]["elements"][0]["action_id"] == ACTION_STOP {
            " [Stop]"
        } else {
            ""
        };
        let text = p["blocks"][0]["text"]["text"].as_str().unwrap_or_default();
        format!("{text}{stop}")
    };
    match (method, p["mode"].as_str()) {
        ("slack/set_status", Some("assistant")) => format!("status {:?}", text("status")),
        ("slack/set_status", _) => format!("session {}", text("status")),
        ("slack/react", _) => format!("eyes {}", text("action")),
        ("slack/tool_post", _) => format!("post {}", message()),
        ("slack/update_message", _) => format!("edit {}", message()),
        ("slack/delete_message", _) => format!("delete {}", text("ts")),
        ("slack/stream_start", _) => format!("stream {:?}", text("markdownText")),
        ("slack/stream_append", _) => format!("append {:?}", text("markdownText")),
        ("slack/stream_stop", _) => "stream ends".to_owned(),
        ("slack/rename_session", _) => format!("title {:?}", text("title")),
        _ => method.to_owned(),
    }
}

#[async_trait]
impl SlackToolIo for Slack {
    async fn request(
        &self,
        method: &str,
        params: Value,
        _: Duration,
    ) -> Result<Value, SlackTransportError> {
        let hangs = *self.hangs.lock().unwrap() == Some(method);
        let answer = self.answer(method, params);
        if hangs {
            std::future::pending::<()>().await;
        }
        answer
    }
}

/// The same Slack behind a transport slot.
struct Socket(Arc<Slack>);

#[async_trait]
impl SlackTransport for Socket {
    async fn request(
        &self,
        method: &str,
        params: Value,
        _: Duration,
    ) -> Result<Value, SlackTransportError> {
        self.0.answer(method, params)
    }
}

/// The host with one run.
struct Host {
    events: broadcast::Sender<ThreadLive>,
    busy: AtomicBool,
    allowed: AtomicBool,
    streaming: Mutex<HashSet<u64>>,
    stopped: Mutex<Vec<RuntimeMode>>,
    refuse_stop: AtomicBool,
    /// Threads whose run is over whatever `busy` says.
    done: Mutex<HashSet<String>>,
}

#[async_trait]
impl UnifiedChannelInboundSink for Host {
    async fn deliver_inbound(
        &self,
        _: UnifiedInboundMessage,
        _: OnAccepted<'_>,
    ) -> Result<ThreadId, String> {
        Err("not asked here".into())
    }
    async fn is_thread_running(&self, thread: &ThreadId) -> bool {
        let done = self.done.lock().unwrap().contains(thread.as_str());
        !done && self.busy.load(Ordering::SeqCst)
    }
    async fn watch_thread_live(&self, _: &ThreadId) -> Option<broadcast::Receiver<ThreadLive>> {
        Some(self.events.subscribe())
    }
    async fn watch_thread_text(
        &self,
        _: &ThreadId,
    ) -> Option<(broadcast::Receiver<ThreadLive>, Vec<StreamingItem>)> {
        Some((self.events.subscribe(), Vec::new()))
    }
    fn thread_streams(&self, _: &ThreadId, stream: u64) -> bool {
        self.streaming.lock().unwrap().contains(&stream)
    }
    fn active_run(&self, _: &ThreadId) -> Option<String> {
        Some("r".into())
    }
    fn live_output_allowed(&self, _: &ThreadId) -> bool {
        self.allowed.load(Ordering::SeqCst)
    }
    async fn interrupt_thread(
        &self,
        _: &ThreadId,
        ceiling: RuntimeMode,
        _: String,
    ) -> Result<bool, String> {
        if self.refuse_stop.load(Ordering::SeqCst) {
            return Err("not allowed".into());
        }
        self.stopped.lock().unwrap().push(ceiling);
        Ok(self.busy.swap(false, Ordering::SeqCst))
    }
}

struct Rig {
    slack: Arc<Slack>,
    host: Arc<Host>,
    live: SlackLive,
    store: Arc<SlackConversationStore>,
    scans: Arc<Mutex<Vec<ThreadId>>>,
    _dir: tempfile::TempDir,
}

impl Rig {
    fn new(one_click: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let state = SlackLiveState::open(dir.path());
        Self::with(one_click, dir, state)
    }

    fn with(one_click: bool, dir: tempfile::TempDir, state: SlackLiveState) -> Self {
        let slack = Arc::new(Slack::default());
        let folder = dir.path().join("channels/slack");
        let manager = SlackChannelManager::open_at(
            &folder,
            folder.join("secrets"),
            Arc::new(InMemoryControlLeaseBackend::new()),
        )
        .unwrap();
        manager
            .upsert_oauth_connection(CONNECTION, TEAM, Some("U00000BOT"), None, now_ms())
            .unwrap();
        manager
            .update_routing(
                CONNECTION,
                None,
                Some(SlackAuthMode::Workspace),
                Some(RuntimeMode::FullAccess),
                None,
                None,
                None,
                now_ms(),
            )
            .unwrap();
        let hop = if one_click {
            let slack = slack.clone();
            SlackHop::one_click(move |_| Some((slack.clone() as _, 7)))
        } else {
            let socket = slack.clone();
            let (events, _) = mpsc::unbounded_channel();
            let slot = TransportSlot::new(
                Some(Arc::new(move |_| Ok(Arc::new(Socket(socket.clone())) as _))),
                events,
            );
            SlackHop::personal(Arc::new(slot), |_| Some(7))
        };
        let host = Arc::new(Host {
            events: broadcast::channel(64).0,
            busy: AtomicBool::new(true),
            allowed: AtomicBool::new(true),
            streaming: Mutex::default(),
            stopped: Mutex::default(),
            refuse_stop: AtomicBool::new(false),
            done: Mutex::default(),
        });
        let store = Arc::new(SlackConversationStore::open_in_memory().unwrap());
        let scans: Arc<Mutex<Vec<ThreadId>>> = Arc::default();
        let scanned = scans.clone();
        let live = SlackLive {
            state,
            hop,
            agent: Arc::default(),
            manager: Arc::new(manager),
            conversations: Some(store.clone()),
            sink: host.clone(),
            scan: Arc::new(move |thread| scanned.lock().unwrap().push(thread)),
        };
        Self {
            slack,
            host,
            live,
            store,
            scans,
            _dir: dir,
        }
    }

    fn ask(&self, thread: &str, target: Target) {
        self.live.follow(SlackMessage {
            thread: &ThreadId::new(thread),
            linked: target.is_dm,
            target,
            text: "Fix the build",
            since_ms: now_ms(),
            created: false,
        });
    }

    fn emit(&self, event: ThreadLive) {
        let _ = self.host.events.send(event);
    }

    fn say(&self, stream: u64, offset: u64, text: &str) {
        self.host.streaming.lock().unwrap().insert(stream);
        self.emit(ThreadLive::Text {
            item_id: goat2_contracts::ItemId::new(format!("a{stream}")),
            stream,
            offset,
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            text: text.into(),
        });
    }

    /// The item ends, and its log lines come after.
    fn said(&self, stream: u64) {
        self.host.streaming.lock().unwrap().remove(&stream);
        self.emit(ThreadLive::TextDone {
            item_id: goat2_contracts::ItemId::new(format!("a{stream}")),
        });
    }

    /// The run ends with an answer the outbox has read.
    async fn end(&self, thread: &str, seq: u64) {
        self.host.busy.store(false, Ordering::SeqCst);
        self.emit(finished(seq));
        self.emit(answer(seq + 1, "result"));
        pass(100).await;
        self.live.state.outbox_read(&ThreadId::new(thread), seq + 1);
        pass(1000).await;
    }

    /// The pressed button of the last progress message.
    fn click(&self) -> SlackClick {
        let posted = self.slack.last("slack/tool_post");
        let button = &posted["blocks"][1]["elements"][0];
        assert_eq!(button["action_id"], ACTION_STOP);
        let ts = format!("1700000900.{:06}", *self.slack.posts.lock().unwrap() - 1);
        SlackClick {
            connection_id: CONNECTION.into(),
            team_id: TEAM.into(),
            channel_id: CHANNEL.into(),
            user_id: "U00000002".into(),
            message_ts: Some(ts),
            value: Some(button["value"].as_str().unwrap().to_owned()),
            at_ms: now_ms(),
        }
    }

    /// The same press as the deployed bridge tells it.
    fn blind_click(&self) -> SlackClick {
        SlackClick {
            message_ts: None,
            value: None,
            ..self.click()
        }
    }
}

fn mention(root: &str) -> Target {
    Target {
        connection_id: CONNECTION.into(),
        team_id: TEAM.into(),
        channel_id: CHANNEL.into(),
        user_id: "U00000001".into(),
        message_ts: root.into(),
        inbound_thread_ts: None,
        is_dm: false,
        conversation_thread_ts: Some(root.into()),
    }
}

fn dm(thread_ts: Option<&str>) -> Target {
    Target {
        channel_id: "D000000001".into(),
        inbound_thread_ts: thread_ts.map(str::to_owned),
        is_dm: true,
        conversation_thread_ts: None,
        ..mention(ROOT)
    }
}

fn plan(first: &str) -> Value {
    json!({"type": "todo_list", "planId": "p", "steps": [
        {"id": "1", "text": first, "status": "running"},
        {"id": "2", "text": "Run <!channel> tests", "status": "pending"},
    ]})
}

/// Status, plan, streamed answer and clean-up, the same calls in both modes.
#[tokio::test(start_paused = true)]
async fn a_turn_looks_the_same_in_both_modes() {
    let mut seen = Vec::new();
    for one_click in [false, true] {
        let rig = Rig::new(one_click);
        rig.ask("thr_1", mention(ROOT));
        pass(2000).await;
        assert_eq!(rig.slack.all(), ["status \"Working…\""]);
        rig.emit(started("i1", "running", json!({"type": "web_search"})));
        pass(2000).await;
        rig.emit(started("p1", "running", plan("CANARY")));
        pass(4000).await;
        rig.say(1, 0, "All ");
        rig.say(1, 4, "green");
        pass(1000).await;
        rig.say(1, 9, ".");
        rig.said(1);
        pass(500).await;
        rig.end("thr_1", 5).await;
        let all = rig.slack.all();
        assert!(!all.join("\n").contains("CANARY"), "{all:?}");
        seen.push(all);
        // The record holds what Slack confirmed, for the outbox.
        let records = rig.store.streamed("thr_1").unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].shown(), "All green.");
        assert!(!rig.live.agent.stream_open("thr_1"));
        assert!(!rig.scans.lock().unwrap().is_empty());
        assert!(rig.live.current(&ThreadId::new("thr_1")).is_none());
    }
    assert_eq!(seen[0], seen[1]);
    assert_eq!(
        seen[0],
        [
            "status \"Working…\"",
            "status \"Searching the web…\"",
            "post Searching the web… (step 1 of 2) [Stop]",
            // Slack drops a status when the bot writes a message.
            "status \"Searching the web… (step 1 of 2)\"",
            "stream \"All green\"",
            "append \".\"",
            "stream ends",
            "status \"\"",
            &format!("delete {POSTED}"),
        ]
    );
}

/// Only a linked person in a direct message reads step text, and it cannot mention, link or format.
#[tokio::test(start_paused = true)]
async fn plan_text_is_plain_and_only_for_a_private_reader() {
    let rig = Rig::new(true);
    rig.ask("thr_1", dm(Some(ROOT)));
    pass(500).await;
    rig.emit(started("p1", "running", plan("*Read* <!channel>")));
    pass(3000).await;
    let posted = rig.slack.last("slack/tool_post");
    assert_eq!(posted["blocks"][0]["text"]["type"], "plain_text");
    let shown = posted["blocks"][0]["text"]["text"].as_str().unwrap();
    assert_eq!(shown.lines().nth(1), Some("▸ *Read* <!channel>"));
    assert_eq!(posted["text"], "Working… (1/2)", "no step text to parse");
    assert_eq!(posted["threadTs"], ROOT);
}

#[tokio::test(start_paused = true)]
async fn a_short_run_shows_a_status_and_no_message() {
    let rig = Rig::new(true);
    rig.ask("thr_1", mention(ROOT));
    pass(5000).await;
    rig.end("thr_1", 5).await;
    assert_eq!(rig.slack.all(), ["status \"Working…\"", "status \"\""]);
}

/// F5: Slack drops a status after two minutes. The message comes after 8 s, with Stop.
#[tokio::test(start_paused = true)]
async fn a_long_run_gets_a_message_and_its_status_is_set_again() {
    let rig = Rig::new(false);
    rig.ask("thr_1", mention(ROOT));
    pass(7500).await;
    assert_eq!(rig.slack.count(), 1);
    pass(10_000).await;
    assert_eq!(
        rig.slack.seen(1),
        ["post Working… [Stop]", "status \"Working…\""]
    );
    let before = rig.slack.count();
    pass(40_000).await;
    assert_eq!(rig.slack.count(), before);
    // The elapsed minutes change the text; without them the refresh does.
    pass(60_000).await;
    let again = rig.slack.seen(before);
    assert!(again.contains(&"status \"Working… · 1 min\"".to_owned()));
    let params = rig.slack.last("slack/set_status");
    assert_eq!(params["loadingMessages"], json!([params["status"]]));
    assert_eq!(params["threadTs"], ROOT);
}

/// F4 and its kin: without a status text the message comes at once, and the marks leave at the end.
#[tokio::test(start_paused = true)]
async fn without_a_status_text_there_is_a_mark_and_an_early_message() {
    for (refused, mark, unmark) in [
        (vec!["assistant"], "session processing", "session active"),
        (vec!["assistant", "agent"], "eyes add", "eyes remove"),
    ] {
        let rig = Rig::new(true);
        for kind in &refused {
            rig.slack.refuse(kind, "feature_disabled");
        }
        rig.ask("thr_1", mention(ROOT));
        pass(1500).await;
        rig.end("thr_1", 5).await;
        let mut want = vec!["status \"Working…\""];
        want.extend((refused.len() == 2).then_some("session processing"));
        let gone = format!("delete {POSTED}");
        want.extend([mark, "post Working… [Stop]", unmark, &gone]);
        assert_eq!(rig.slack.all(), want);
    }
}

/// A direct message outside a thread has no place for a status text or a stream. A slash command has no message.
#[tokio::test(start_paused = true)]
async fn a_plain_direct_message_and_a_command_get_the_message() {
    let rig = Rig::new(true);
    rig.ask("thr_1", dm(None));
    pass(500).await;
    rig.say(1, 0, "Hello there");
    pass(1500).await;
    assert_eq!(
        rig.slack.all(),
        ["session processing", "post Writing the reply… [Stop]"]
    );
    let rig = Rig::new(true);
    rig.ask(
        "thr_1",
        Target {
            message_ts: String::new(),
            conversation_thread_ts: None,
            ..mention(ROOT)
        },
    );
    pass(1500).await;
    assert_eq!(rig.slack.all(), ["post Working… [Stop]"]);
}

/// The person can answer a card in Slack only where the runtime posts one.
#[tokio::test(start_paused = true)]
async fn a_waiting_run_says_where_to_answer() {
    for (one_click, text) in [
        (false, "Waiting for your answer…"),
        (true, "Waiting for your answer in GOAT"),
    ] {
        let rig = Rig::new(one_click);
        rig.ask("thr_1", mention(ROOT));
        pass(500).await;
        rig.emit(super::super::tests::opened(3, "req"));
        pass(2000).await;
        assert_eq!(rig.slack.seen(1), [format!("status {text:?}")]);
    }
}

#[tokio::test(start_paused = true)]
async fn stop_ends_the_run_in_both_modes() {
    for one_click in [false, true] {
        let rig = Rig::new(one_click);
        rig.ask("thr_1", mention(ROOT));
        pass(9000).await;
        let before = rig.slack.count();
        assert!(rig.live.clicked(rig.click()).await);
        // At least once: the second press finds nothing to stop.
        assert!(!rig.live.clicked(rig.click()).await);
        pass(1000).await;
        assert_eq!(rig.slack.seen(before), ["status \"\"", "edit Stopped."]);
        // An unlinked person never stops with full access.
        assert_eq!(*rig.host.stopped.lock().unwrap(), [RuntimeMode::Auto]);
        pass(60_000).await;
        assert_eq!(rig.slack.count(), before + 2);
    }
}

#[tokio::test(start_paused = true)]
async fn a_refused_stop_leaves_the_run_and_its_button() {
    let rig = Rig::new(true);
    rig.ask("thr_1", mention(ROOT));
    pass(9000).await;
    rig.host.refuse_stop.store(true, Ordering::SeqCst);
    rig.live.clicked(rig.click()).await;
    pass(1000).await;
    assert!(rig.live.current(&ThreadId::new("thr_1")).is_some());
    rig.host.refuse_stop.store(false, Ordering::SeqCst);
    assert!(rig.live.clicked(rig.click()).await);
    pass(1000).await;
    assert!(rig.slack.all().contains(&"edit Stopped.".to_owned()));
}

#[tokio::test(start_paused = true)]
async fn foreign_old_and_unclear_clicks_stop_nothing() {
    let rig = Rig::new(true);
    rig.ask("thr_1", mention(ROOT));
    pass(9000).await;
    let good = rig.click();
    let bad = |change: &dyn Fn(&mut SlackClick)| {
        let mut click = good.clone();
        change(&mut click);
        click
    };
    let clicks = [
        bad(&|c| c.value = Some("{\"t\":\"guess\"}".into())),
        bad(&|c| c.value = Some("not json".into())),
        bad(&|c| c.channel_id = "C000000009".into()),
        bad(&|c| c.message_ts = Some("1700000999.000000".into())),
        bad(&|c| c.team_id = "T000000009".into()),
        // The bridge held it back.
        bad(&|c| c.at_ms -= 121_000),
        // Pressed before this run started.
        SlackClick {
            at_ms: good.at_ms - 60_000,
            ..rig.blind_click()
        },
    ];
    for click in clicks {
        assert!(!rig.live.clicked(click.clone()).await, "{click:?}");
    }
    // Two live buttons in the channel: a click that names neither is nobody's.
    rig.ask("thr_2", mention("1700000200.000100"));
    pass(9000).await;
    assert!(!rig.live.clicked(rig.blind_click()).await);
    assert!(rig.host.stopped.lock().unwrap().is_empty());
    // One is left, and pressed after the other went. The clock of the clicks does not follow the paused one.
    rig.live
        .stop_thread(&ThreadId::new("thr_1"), RuntimeMode::Auto)
        .await;
    rig.host.busy.store(true, Ordering::SeqCst);
    pass(1000).await;
    let later = SlackClick {
        at_ms: now_ms() + 1000,
        ..rig.blind_click()
    };
    assert!(rig.live.clicked(later).await);
    pass(1000).await;
    assert!(rig.live.current(&ThreadId::new("thr_2")).is_none());
}

/// A's run is over and its message still waits for the answer's delivery: a press of its button that names nothing is not
/// about B, the only run left.
#[tokio::test(start_paused = true)]
async fn an_unclear_click_on_an_ended_runs_button_does_not_stop_another_run() {
    let rig = Rig::new(true);
    rig.ask("thr_1", mention(ROOT));
    rig.ask("thr_2", mention("1700000200.000100"));
    pass(9000).await;
    let manager = &rig.live.manager;
    let lease = manager
        .leases()
        .acquire(CONNECTION, "host", now_ms())
        .unwrap();
    let address = goat2_contracts::ReplyAddress {
        channel_id: CHANNEL.into(),
        thread_ts: Some(ROOT.into()),
        team_id: Some(TEAM.into()),
        reply_broadcast: false,
    };
    let key = "reply:thr_1:6";
    manager
        .enqueue_reply(
            CONNECTION,
            "host",
            lease.lease_seq,
            key,
            address,
            "Done.",
            now_ms(),
        )
        .unwrap();
    rig.host.done.lock().unwrap().insert("thr_1".into());
    pass(7000).await;
    assert!(rig.live.current(&ThreadId::new("thr_1")).is_some());
    let pressed = rig.blind_click();
    assert!(!rig.live.clicked(pressed.clone()).await);

    // The press arrives when A's message is gone: B's button is the only one, and still not the one that was pressed.
    rig.live.state.outbox_read(&ThreadId::new("thr_1"), 6);
    let row = manager
        .outbox()
        .claim_due(CONNECTION, lease.lease_seq, now_ms(), 1)
        .unwrap();
    manager
        .outbox()
        .mark_delivered(
            &row[0].outbox_id,
            lease.lease_seq,
            "1700000950.000001",
            now_ms(),
        )
        .unwrap();
    pass(2000).await;
    assert!(rig.live.current(&ThreadId::new("thr_1")).is_none());
    assert!(!rig.live.clicked(pressed).await);
    assert!(rig.host.stopped.lock().unwrap().is_empty());
    let later = SlackClick {
        at_ms: now_ms() + 1000,
        ..rig.blind_click()
    };
    assert!(rig.live.clicked(later).await);
}

/// The answer is out and Slack makes the old message wait for its deletion: its button is not about the next run.
#[tokio::test(start_paused = true)]
async fn the_button_of_a_leaving_message_does_not_stop_the_next_run() {
    let rig = Rig::new(true);
    rig.ask("thr_1", mention(ROOT));
    pass(9000).await;
    rig.slack.refuse("delete_message", "ratelimited");
    rig.end("thr_1", 5).await;
    let seen = rig.slack.all();
    assert_eq!(seen.last().unwrap(), &format!("delete {POSTED}"));
    rig.host.busy.store(true, Ordering::SeqCst);
    pass(5000).await;
    assert!(!rig.live.clicked(rig.click()).await);
    assert!(rig.host.stopped.lock().unwrap().is_empty());
}

/// A reaction Slack may have added although it never said so is taken away with the run.
#[tokio::test(start_paused = true)]
async fn a_mark_without_an_answer_is_cleared() {
    let rig = Rig::new(true);
    rig.slack.refuse("assistant", "feature_disabled");
    rig.slack.refuse("agent", "feature_disabled");
    *rig.slack.hangs.lock().unwrap() = Some("slack/react");
    rig.ask("thr_1", mention(ROOT));
    pass(21_000).await;
    *rig.slack.hangs.lock().unwrap() = None;
    rig.end("thr_1", 5).await;
    let seen = rig.slack.all();
    assert!(seen.contains(&"eyes remove".to_owned()), "{seen:?}");
}

/// The connection was set up again: refusals are forgotten, and a run that goes on shows again.
#[tokio::test(start_paused = true)]
async fn a_connection_that_comes_back_shows_its_runs_again() {
    let rig = Rig::new(false);
    rig.slack.refuse("stream_start", "missing_scope");
    rig.ask("thr_1", mention(ROOT));
    pass(9000).await;
    rig.live.agent.mark_no_customize(CONNECTION);
    rig.live.agent.lock().no_stream.insert(CONNECTION.into());
    rig.live.state.leave_connection(CONNECTION).await;
    pass(1000).await;
    assert!(rig.live.current(&ThreadId::new("thr_1")).is_none());
    let before = rig.slack.count();
    rig.live.connected(CONNECTION).await;
    pass(1000).await;
    assert_eq!(rig.slack.seen(before), ["status \"Working…\""]);
    assert!(rig.live.agent.stream_ok(CONNECTION) && rig.live.agent.customize_ok(CONNECTION));
}

/// F8. Until a message of an earlier process is gone, an unclear click could be about it.
#[tokio::test(start_paused = true)]
async fn a_message_left_by_an_earlier_process_is_deleted() {
    let first = Rig::new(true);
    first.ask("thr_1", mention(ROOT));
    pass(9000).await;
    first.live.state.shutdown().await;
    let posted = first.slack.count();
    assert_eq!(first.slack.seen(posted), [""; 0]);

    let state = SlackLiveState::open(first._dir.path());
    let next = Rig::with(true, tempfile::tempdir().unwrap(), state);
    *next.slack.posts.lock().unwrap() = 5;
    next.ask("thr_2", mention("1700000200.000100"));
    pass(9000).await;
    assert!(!next.live.clicked(next.blind_click()).await);
    let before = next.slack.count();
    next.live.sweep(CONNECTION);
    pass(1000).await;
    assert_eq!(next.slack.seen(before), [format!("delete {POSTED}")]);
    assert_eq!(
        next.slack.last("slack/delete_message")["channelId"],
        CHANNEL
    );
    assert!(next.live.clicked(next.blind_click()).await);
}

/// The status of a Slack thread belongs to the newest message there.
#[tokio::test(start_paused = true)]
async fn a_newer_message_takes_the_status_over() {
    let rig = Rig::new(true);
    rig.ask("thr_1", mention(ROOT));
    pass(9000).await;
    let before = rig.slack.count();
    let newer = Target {
        message_ts: "1700000150.000100".into(),
        ..mention(ROOT)
    };
    rig.ask("thr_1", newer);
    pass(2000).await;
    let mut seen = rig.slack.seen(before);
    seen.sort();
    assert_eq!(
        seen,
        [format!("delete {POSTED}"), "status \"Working…\"".into()]
    );

    // Another person's conversation in the same Slack thread: the older one neither writes nor clears.
    let before = rig.slack.count();
    rig.ask("thr_2", mention(ROOT));
    pass(1000).await;
    rig.live
        .stop_thread(&ThreadId::new("thr_1"), RuntimeMode::Auto)
        .await;
    rig.host.busy.store(true, Ordering::SeqCst);
    pass(1000).await;
    assert_eq!(rig.slack.seen(before), ["status \"Working…\""]);
}

/// A follow-up, or a message typed in GOAT, while the conversation is still watched.
#[tokio::test(start_paused = true)]
async fn a_run_nobody_asked_for_in_slack_is_shown_too() {
    let rig = Rig::new(false);
    rig.ask("thr_1", mention(ROOT));
    pass(1000).await;
    rig.end("thr_1", 5).await;
    let before = rig.slack.count();
    rig.host.busy.store(true, Ordering::SeqCst);
    let run = json!({"type": "run.started", "runId": "r2", "inputIds": [],
        "generation": 1, "engineRef": null});
    rig.emit(line(9, run));
    pass(1000).await;
    assert_eq!(rig.slack.seen(before), ["status \"Working…\""]);
    rig.end("thr_1", 10).await;
    // Nothing happens for long: the conversation is forgotten until its next message.
    pass(300_000).await;
    assert!(rig.live.agent.target("thr_1").is_none());
    assert!(!rig.live.agent.lock().threads.contains_key("thr_1"));
}

/// The name of a bound bot, and the text form where Slack refuses it.
#[tokio::test(start_paused = true)]
async fn a_bound_bot_signs_its_messages_and_streams() {
    for refused in [false, true] {
        let rig = Rig::new(false);
        if refused {
            rig.slack.refuse("tool_post", "missing_scope");
            rig.slack.refuse("stream_start", "missing_scope");
        }
        rig.ask("thr_1", mention(ROOT));
        rig.live.agent.set_bot_name("thr_1", Some("Rex".into()));
        pass(9000).await;
        let posted = rig.slack.last("slack/tool_post");
        rig.say(1, 0, "Done");
        pass(1000).await;
        let stream = rig.slack.last("slack/stream_start");
        assert_eq!(stream["recipientUserId"], "U00000001");
        if refused {
            assert_eq!(posted["text"], "Rex: Working…");
            assert!(posted.get("username").is_none() && stream.get("username").is_none());
        } else {
            assert_eq!(posted["text"], "Working…");
            assert_eq!(
                (&posted["username"], &stream["username"]),
                (&json!("Rex"), &json!("Rex"))
            );
        }
    }
}

/// Whatever ends a stream early, the outbox learns how much Slack confirmed.
#[tokio::test(start_paused = true)]
async fn a_broken_stream_leaves_the_rest_to_the_outbox() {
    let rig = Rig::new(true);
    rig.ask("thr_1", mention(ROOT));
    pass(500).await;
    rig.say(1, 0, "Part one. ");
    pass(1000).await;
    rig.slack.refuse("stream_append", "stream_expired");
    rig.say(1, 10, "Part two.");
    pass(1000).await;
    rig.said(1);
    pass(500).await;
    let records = rig.store.streamed("thr_1").unwrap();
    assert_eq!(records[0].shown(), "Part one. ");
    assert!(rig.slack.all().contains(&"stream ends".to_owned()));

    // Output this host may no longer show is not streamed at all.
    let rig = Rig::new(true);
    rig.ask("thr_1", mention(ROOT));
    pass(500).await;
    rig.host.allowed.store(false, Ordering::SeqCst);
    rig.say(1, 0, "Secret");
    pass(1000).await;
    assert!(!rig.slack.all().iter().any(|c| c.starts_with("stream")));
}

/// Slack's own Stop on a session: every turn shown there, by a person the channel allows.
#[tokio::test(start_paused = true)]
async fn a_session_stop_ends_the_turns_in_that_thread() {
    let rig = Rig::new(true);
    rig.ask("thr_1", mention(ROOT));
    pass(9000).await;
    let click = || SlackClick {
        at_ms: now_ms(),
        ..rig.blind_click()
    };
    rig.live
        .session_stopped(click(), Some("1700000999.000100"))
        .await;
    assert!(rig.host.stopped.lock().unwrap().is_empty());
    rig.live.session_stopped(click(), Some(ROOT)).await;
    pass(1000).await;
    assert_eq!(rig.host.stopped.lock().unwrap().len(), 1);
    assert!(rig.slack.all().contains(&"edit Stopped.".to_owned()));
}

/// A token Slack rejects is not tried for every message, and a new one starts over.
#[tokio::test(start_paused = true)]
async fn a_revoked_token_backs_off() {
    let rig = Rig::new(true);
    for kind in ["assistant", "tool_post"] {
        rig.slack.refuse(kind, "token_revoked");
    }
    for turn in 0..20 {
        rig.ask(
            &format!("thr_{turn}"),
            mention(&format!("17000002{turn:02}.000100")),
        );
    }
    pass(500).await;
    let tried = |rig: &Rig| {
        let all = rig.slack.all();
        all.iter().filter(|c| c.starts_with("status \"W")).count()
    };
    assert_eq!(tried(&rig), 1);
    rig.live.connected(CONNECTION).await;
    rig.ask("thr_99", mention("1700000299.000100"));
    pass(500).await;
    assert_eq!(tried(&rig), 2);
}

#[test]
fn answers_of_slack_keep_their_meaning() {
    use SlackTransportError as E;
    let refused = |code: &str| E::Slack {
        slack_error: code.into(),
        message: String::new(),
    };
    let failed = |code: &str| E::Failed {
        code: code.into(),
        message: String::new(),
    };
    let limited = E::RateLimited {
        message: String::new(),
        retry_after_ms: Some(9000),
    };
    for (err, repeated, once) in [
        (
            E::NotSent(String::new()),
            Outcome::HopUnavailable,
            Outcome::HopUnavailable,
        ),
        (
            E::Refused(String::new()),
            Outcome::HopUnavailable,
            Outcome::HopUnavailable,
        ),
        (
            limited,
            Outcome::RetryAfter(Duration::from_secs(9)),
            Outcome::RetryAfter(Duration::from_secs(9)),
        ),
        (
            refused("token_revoked"),
            Outcome::AuthRejected,
            Outcome::AuthRejected,
        ),
        (refused("message_not_found"), Outcome::Gone, Outcome::Gone),
        (
            refused("not_in_channel"),
            Outcome::Refused,
            Outcome::Refused,
        ),
        (failed("bad_request"), Outcome::Refused, Outcome::Refused),
        (
            failed("transport"),
            Outcome::RetryAfter(RETRY),
            Outcome::Ambiguous,
        ),
        (
            E::Lost(String::new()),
            Outcome::RetryAfter(RETRY),
            Outcome::Ambiguous,
        ),
        (
            E::Timeout(RETRY),
            Outcome::RetryAfter(RETRY),
            Outcome::Ambiguous,
        ),
    ] {
        assert_eq!(
            outcome(Err(err.clone()), true).map(|_| ()),
            repeated,
            "{err}"
        );
        assert_eq!(outcome(Err(err.clone()), false).map(|_| ()), once, "{err}");
    }
}

#[test]
fn slack_timestamps_are_read_to_the_millisecond() {
    assert_eq!(slack_ts_ms("1700000100.123456"), Some(1_700_000_100_123));
    for bad in ["", "1700000100", "x.123456", "1700000100.1"] {
        assert_eq!(slack_ts_ms(bad), None, "{bad}");
    }
}
