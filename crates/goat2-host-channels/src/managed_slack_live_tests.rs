//! One-click Slack through the real runtime and a local Slack Web API: a streamed answer is posted once, Stop comes
//! through the bridge, and progress messages do not outlive their process or connection.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::{Json, Router, http::Uri};
use serde_json::json;

use super::super::unified_outbox::{Replies, dispatch_outbound_for_thread};
use super::*;

const CHANNEL: &str = "C000ALPHA";
const USER: &str = "U000ALICE";
/// A workspace without status texts: the progress message comes at once.
const PLAIN: [&str; 2] = ["assistant.threads.setStatus", "agents.sessions.setStatus"];
const WAIT: Duration = Duration::from_secs(15);

/// The Web API: every call goes to the test. `refused`: the methods this workspace lacks.
struct Api {
    calls: mpsc::UnboundedReceiver<(String, Value)>,
    base: String,
}

impl Api {
    async fn start(refused: &'static [&'static str]) -> Self {
        let (tx, calls) = mpsc::unbounded_channel();
        let handler = move |uri: Uri, body: String| {
            let tx = tx.clone();
            async move {
                let method = uri.path().trim_start_matches('/').to_owned();
                let answer = match method.as_str() {
                    refusal if refused.contains(&refusal) => {
                        json!({"ok": false, "error": "feature_disabled"})
                    }
                    "chat.postMessage" => json!({"ok": true, "ts": "1700000900.000001"}),
                    "chat.startStream" => json!({"ok": true, "ts": "1700000800.000001"}),
                    _ => json!({"ok": true}),
                };
                let body = serde_json::from_str(&body).unwrap_or(Value::Null);
                let _ = tx.send((method, body));
                Json(answer)
            }
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(handler);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { calls, base }
    }

    /// The next call of `method`; others before it are passed over.
    async fn until(&mut self, method: &str) -> Value {
        let found = async {
            loop {
                let (called, body) = self.calls.recv().await.unwrap();
                if called == method {
                    return body;
                }
            }
        };
        tokio::time::timeout(WAIT, found).await.expect(method)
    }
}

/// The host with one run and the replies in its log.
struct Run {
    live: broadcast::Sender<ThreadLive>,
    busy: AtomicBool,
    streaming: Mutex<HashSet<u64>>,
    replies: Mutex<Vec<ChannelReplyItem>>,
}

#[async_trait]
impl UnifiedChannelInboundSink for Run {
    async fn deliver_inbound(&self, msg: UnifiedInboundMessage) -> Result<ThreadId, String> {
        Ok(ThreadId::new(msg.suggested_thread_id))
    }
    async fn read_thread_reply_items(
        &self,
        _: &ThreadId,
        after: u64,
    ) -> Result<ReplyItems, String> {
        let mut items = self.replies.lock().unwrap().clone();
        items.retain(|r| r.seq > after);
        let last = items.last().map_or(after, |r| r.seq);
        // A read of the log takes a while: another scan may start meanwhile.
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        Ok((items, last))
    }
    async fn is_thread_running(&self, _: &ThreadId) -> bool {
        self.busy.load(Ordering::SeqCst)
    }
    async fn watch_thread_live(&self, _: &ThreadId) -> Option<broadcast::Receiver<ThreadLive>> {
        Some(self.live.subscribe())
    }
    async fn watch_thread_text(
        &self,
        _: &ThreadId,
    ) -> Option<(broadcast::Receiver<ThreadLive>, Vec<StreamingItem>)> {
        let streaming = self.streaming.lock().unwrap();
        // What streamed before anyone watched.
        let items = streaming.iter().map(|stream| StreamingItem {
            item_id: item_id(),
            stream: *stream,
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            base: 0,
            text: "Checking the tests. ".into(),
        });
        Some((self.live.subscribe(), items.collect()))
    }
    fn thread_streams(&self, _: &ThreadId, stream: u64) -> bool {
        self.streaming.lock().unwrap().contains(&stream)
    }
    fn active_run(&self, _: &ThreadId) -> Option<String> {
        Some("run_1".into())
    }
    fn live_output_allowed(&self, _: &ThreadId) -> bool {
        true
    }
    async fn interrupt_thread(
        &self,
        _: &ThreadId,
        _: RuntimeMode,
        _: String,
    ) -> Result<bool, String> {
        Ok(self.busy.swap(false, Ordering::SeqCst))
    }
}

fn item_id() -> goat2_contracts::ItemId {
    goat2_contracts::ItemId::new("item_1")
}

fn run() -> (Arc<Run>, Arc<dyn UnifiedChannelInboundSink>) {
    let run = Arc::new(Run {
        live: broadcast::channel(64).0,
        busy: AtomicBool::new(true),
        streaming: Mutex::default(),
        replies: Mutex::default(),
    });
    (run.clone(), run)
}

fn reply(seq: u64, text: &str) -> ChannelReplyItem {
    ChannelReplyItem {
        seq,
        run_id: Some("run_1".into()),
        text: text.into(),
        is_result: true,
    }
}

fn mention(ts: &str) -> Value {
    json!({"platform": "slack", "kind": "message", "eventType": "app_mention", "channelType": "channel",
        "externalScopeId": TEAM_A, "connectionId": A, "channelId": CHANNEL, "messageId": ts,
        "senderId": USER, "text": "<@U00000BOT> fix the build", "dedupKey": format!("slack:event:{ts}")})
}

/// The only conversation of the test's connection that answers under `root`.
fn thread_of(deps: &RuntimeDeps, root: &str) -> ThreadId {
    let live = deps.slack_agent.lock();
    let mut threads = live.threads.iter();
    let (id, _) = threads
        .find(|(_, s)| s.target.as_ref().is_some_and(|t| t.message_ts == root))
        .expect("a followed conversation");
    ThreadId::new(id.clone())
}

async fn eventually(mut done: impl FnMut() -> bool) {
    let wait = async {
        while !done() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(WAIT, wait).await.expect("in time");
}

#[tokio::test]
async fn a_streamed_answer_is_never_posted_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut api = Api::start(&[]).await;
    let mgr = manager(dir.path()).with_slack_api_base(api.base.clone());
    let deps = &mgr.supervisor().deps;
    let (run, sink) = run();
    let root = "1700000100.000100";
    run.streaming.lock().unwrap().insert(1);
    process_managed_slack_frame(deps, &sink, &mention(root))
        .await
        .unwrap();
    let thread = thread_of(deps, root);
    // The status and the stream come from two tasks: either may be first.
    let start = api.until("chat.startStream").await;
    assert_eq!(start["markdown_text"], "Checking the tests. ");
    assert_eq!(
        (&start["channel"], &start["thread_ts"]),
        (&json!(CHANNEL), &json!(root))
    );
    assert_eq!(start["recipient_user_id"], USER);
    run.live
        .send(ThreadLive::Text {
            item_id: item_id(),
            stream: 1,
            offset: 20,
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            text: "All pass.".into(),
        })
        .unwrap();
    assert_eq!(
        api.until("chat.appendStream").await["markdown_text"],
        "All pass."
    );

    // The result leaves out what the run said before. While the stream is open its line waits.
    run.replies.lock().unwrap().push(reply(6, "All pass."));
    let local = || dispatch_outbound_for_thread(deps, Replies::Local(&sink), &thread);
    let cursor = || {
        deps.managed_slack_convs
            .get(thread.as_str())
            .unwrap()
            .notified_seq
    };
    let rows = || deps.slack.outbox().list_by_connection(A).unwrap();
    local().await;
    assert_eq!((cursor(), rows().len()), (0, 0));

    run.streaming.lock().unwrap().clear();
    run.live
        .send(ThreadLive::TextDone { item_id: item_id() })
        .unwrap();
    api.until("chat.stopStream").await;
    // The stream's own scan and two more at once: only one may see the record.
    tokio::join!(local(), local());
    eventually(|| cursor() == 6).await;
    tokio::join!(local(), local());
    assert!(rows().is_empty(), "{:?}", rows());
    let store = deps.slack_streams.as_ref().unwrap();
    assert!(store.streamed(thread.as_str()).unwrap().is_empty());

    // What no stream showed is posted.
    run.replies
        .lock()
        .unwrap()
        .push(reply(7, "One more thing."));
    local().await;
    assert_eq!(rows()[0].idempotency_key, format!("reply:{thread}:7"));
    // An answer of the Hub was never streamed here, whatever a local record says.
    let text = "From the Hub.";
    store
        .begin_streamed(thread.as_str(), "run_1", text, text.len(), now_ms(), 60_000)
        .unwrap();
    let conv = deps.managed_slack_convs.get(thread.as_str()).unwrap();
    let route = ChannelRoute {
        connection: A.into(),
        conversation: thread.to_string(),
        slack_address: Some(conv.reply_address),
        notified_seq: 7,
    };
    dispatch_outbound_for_thread(deps, Replies::Hub(&route, 8, text), &thread).await;
    assert!(rows().iter().any(|row| row.text == text));
    mgr.shutdown().await;
}

/// Slack stops taking the stream: the outbox posts what it did not confirm, and only that.
#[tokio::test]
async fn the_rest_of_a_broken_stream_is_posted_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut api = Api::start(&["chat.appendStream"]).await;
    let mgr = manager(dir.path()).with_slack_api_base(api.base.clone());
    let deps = &mgr.supervisor().deps;
    let (run, sink) = run();
    let root = "1700000100.000100";
    run.streaming.lock().unwrap().insert(1);
    process_managed_slack_frame(deps, &sink, &mention(root))
        .await
        .unwrap();
    let thread = thread_of(deps, root);
    api.until("chat.startStream").await;
    run.live
        .send(ThreadLive::Text {
            item_id: item_id(),
            stream: 1,
            offset: 20,
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            text: "All pass.".into(),
        })
        .unwrap();
    api.until("chat.appendStream").await;
    let full = "Checking the tests. All pass.";
    run.replies.lock().unwrap().push(reply(6, full));
    run.streaming.lock().unwrap().clear();
    run.live
        .send(ThreadLive::TextDone { item_id: item_id() })
        .unwrap();
    let rows = || deps.slack.outbox().list_by_connection(A).unwrap();
    eventually(|| !rows().is_empty()).await;
    for _ in 0..2 {
        dispatch_outbound_for_thread(deps, Replies::Local(&sink), &thread).await;
    }
    let texts: Vec<_> = rows().into_iter().map(|row| row.text).collect();
    assert_eq!(texts, ["All pass."]);
    mgr.shutdown().await;
}

/// The exact frames of the bridge, now and deployed. It may bring one late or twice.
#[tokio::test]
async fn stop_through_the_bridge_ends_the_right_run_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut api = Api::start(&PLAIN).await;
    let mgr = manager(dir.path()).with_slack_api_base(api.base.clone());
    let deps = &mgr.supervisor().deps;
    let (run, sink) = run();
    let send = async |frame: Value| {
        process_managed_slack_frame(deps, &sink, &frame)
            .await
            .unwrap();
    };
    let ts = |ms: u64| format!("{}.{:03}000", ms / 1000, ms % 1000);
    let frame = |extra: Value| {
        let mut frame = json!({"platform": "slack", "kind": "interaction", "externalScopeId": TEAM_A,
            "connectionId": A, "channelId": CHANNEL, "senderId": USER, "interactionId": "trigger",
            "receivedAt": now_ms() / 1000});
        let fields = extra.as_object().unwrap().clone();
        frame.as_object_mut().unwrap().extend(fields);
        frame
    };

    send(mention("1700000100.000100")).await;
    let posted = api.until("chat.postMessage").await;
    let button = &posted["blocks"][1]["elements"][0];
    assert_eq!(button["action_id"], "goat_stop_run");
    let click = |key: &str, changes: Value| {
        let mut click = frame(
            json!({"eventType": "block_actions", "messageId": "1700000900.000001",
            "threadId": "1700000100.000100", "actionTs": ts(now_ms()), "senderTeamId": TEAM_A,
            "action_id": "goat_stop_run", "value": button["value"], "dedupKey": key}),
        );
        let changes = changes.as_object().unwrap().clone();
        click.as_object_mut().unwrap().extend(changes);
        click
    };
    let old = ts(now_ms() - 10 * 60_000);
    for (index, changes) in [
        json!({"action_id": "goat_request_approve"}),
        json!({"eventType": "view_submission"}),
        json!({"senderTeamId": TEAM_B}),
        json!({"value": "{\"t\":\"another\"}"}),
        json!({"messageId": "1700000901.000001"}),
        json!({"actionTs": old}),
        json!({"actionTs": null, "receivedAt": null}),
        json!({"dedupKey": null}),
    ]
    .into_iter()
    .enumerate()
    {
        send(click(&format!("bad-{index}"), changes.clone())).await;
        assert!(run.busy.load(Ordering::SeqCst), "{changes}");
    }
    send(click("good", json!({}))).await;
    assert!(!run.busy.load(Ordering::SeqCst));
    let closed = api.until("chat.update").await;
    assert_eq!(closed["text"], "Stopped.");
    assert!(closed["blocks"].get(1).is_none(), "no button is left");

    // The next run is safe from the same press.
    run.busy.store(true, Ordering::SeqCst);
    send(mention("1700000200.000100")).await;
    api.until("chat.postMessage").await;
    let thread = thread_of(deps, "1700000200.000100");
    send(click("good", json!({"value": null, "action_id": null}))).await;
    assert!(run.busy.load(Ordering::SeqCst));
    // The deployed bridge tells neither button nor message, and there is one button.
    eventually(|| deps.slack_live.has_button(&thread)).await;
    send(frame(json!({"dedupKey": "deployed"}))).await;
    assert!(!run.busy.load(Ordering::SeqCst));
    api.until("chat.update").await;

    // Slack's own Stop. It needs a person and a date.
    run.busy.store(true, Ordering::SeqCst);
    send(mention("1700000300.000100")).await;
    api.until("chat.postMessage").await;
    let session = |key: &str, changes: Value| {
        let mut stop = frame(
            json!({"kind": "agent_session_stopped", "eventType": "agent_session_stopped",
            "threadId": "1700000300.000100", "eventTs": ts(now_ms()), "streamingMessageTs": [],
            "dedupKey": key}),
        );
        let changes = changes.as_object().unwrap().clone();
        stop.as_object_mut().unwrap().extend(changes);
        stop
    };
    send(session("s-1", json!({"senderId": null}))).await;
    send(session(
        "s-2",
        json!({"eventTs": ts(now_ms() - 10 * 60_000)}),
    ))
    .await;
    send(session("s-3", json!({"threadId": "1700000100.000100"}))).await;
    assert!(run.busy.load(Ordering::SeqCst));
    send(session("s-4", json!({}))).await;
    assert!(!run.busy.load(Ordering::SeqCst));
    mgr.shutdown().await;
}

/// F8 and a disconnect.
#[tokio::test]
async fn a_progress_message_does_not_outlive_its_process_or_connection() {
    let dir = tempfile::tempdir().unwrap();
    let mut api = Api::start(&PLAIN).await;
    let (_, sink) = run();
    let mgr = manager(dir.path()).with_slack_api_base(api.base.clone());
    process_managed_slack_frame(&mgr.supervisor().deps, &sink, &mention("1700000100.000100"))
        .await
        .unwrap();
    api.until("chat.postMessage").await;
    let deps = &mgr.supervisor().deps;
    let thread = thread_of(deps, "1700000100.000100");
    eventually(|| deps.slack_live.has_button(&thread)).await;
    mgr.shutdown().await;
    drop(mgr);

    let mgr = manager(dir.path()).with_slack_api_base(api.base.clone());
    mgr.start(sink.clone());
    let gone = api.until("chat.delete").await;
    assert_eq!(gone["ts"], "1700000900.000001");
    process_managed_slack_frame(&mgr.supervisor().deps, &sink, &mention("1700000200.000100"))
        .await
        .unwrap();
    api.until("chat.postMessage").await;
    let deps = &mgr.supervisor().deps;
    let thread = thread_of(deps, "1700000200.000100");
    eventually(|| deps.slack_live.has_button(&thread)).await;
    let off = serde_json::from_value(json!({"op": "update_routing", "platform": "slack",
        "connectionId": A, "enabled": false}))
    .unwrap();
    mgr.handle_op(off, Default::default()).await.unwrap();
    api.until("chat.delete").await;
    mgr.shutdown().await;
}
