//! Moved from host-core Slack runtime tests; these need bot services.

use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeScript, assistant_item};
use crate::engine::{EngineEvent, TurnOutcome};
use crate::stall::StallRecorder;
use async_trait::async_trait;
use goat2_contracts::{
    EngineItemLocator, ItemId, LogEvent, NotifyKind, SlackAuthMode, SlackChannelOp,
    SlackChannelScope, SlackCredentialsInput, SlackOutboxStatus, ThreadId, ThreadKind,
    UserNotified,
};
use goat2_host_channels::slack_agent::{LOADING_MESSAGES, Shown};
use goat2_host_channels::slack_transport::{SlackBridgeEvent, SlackTransport, SlackTransportError};
use goat2_host_slack::slack_runtime::{
    DEFAULT_CONNECTION_ID, SlackRuntime, TransportFactory, runtime, test_flush_once as flush_once,
    test_handle_command as handle_command, test_install as install,
    test_scan_thread as scan_thread,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

const APP_TOKEN: &str = concat!("xap", "p-1-A0TEST-1234567890-abcdefabcdef0123456789");
const BOT_TOKEN: &str = concat!("xox", "b-1234567890-1234567890123-SecretBotTokenValue");
const CHANNEL: &str = "C0123456789";

type Answer = Box<dyn Fn(&str, &Value) -> Result<Value, SlackTransportError> + Send + Sync>;

/// Stands in for the Slack transport: records every request, answers from [Answer].
struct FakeHelper {
    calls: Mutex<Vec<(String, Value)>>,
    answer: Mutex<Answer>,
    /// How long slack/start takes (to hold a start open while something races it).
    start_delay: Mutex<Duration>,
    /// How long slack/stop takes (to hold a bridge stop open while shutdown races it).
    stop_delay: Mutex<Duration>,
}

#[async_trait]
impl SlackTransport for FakeHelper {
    async fn request(
        &self,
        method: &str,
        params: Value,
        _timeout: Duration,
    ) -> Result<Value, SlackTransportError> {
        let answer = (self.answer.lock().unwrap())(method, &params);
        self.calls.lock().unwrap().push((method.to_owned(), params));
        let delay = *self.start_delay.lock().unwrap();
        if method == "slack/start" && !delay.is_zero() {
            // discipline-allow: test-fixed-sleep fake helper start delay the test injects (moved verbatim from goat2-host-core)
            tokio::time::sleep(delay).await;
        }
        let delay = *self.stop_delay.lock().unwrap();
        if method == "slack/stop" && !delay.is_zero() {
            // discipline-allow: test-fixed-sleep fake helper stop delay the test injects (moved verbatim from goat2-host-core)
            tokio::time::sleep(delay).await;
        }
        answer
    }
}

fn default_answer(method: &str, _params: &Value) -> Result<Value, SlackTransportError> {
    Ok(match method {
        "slack/auth_test" => json!({ "teamId": "T0123", "botUserId": "U0BOT", "teamName": "Acme" }),
        "slack/start" => json!({ "state": "connected" }),
        "slack/post" => json!({ "outcome": "delivered", "ts": "1700000500.000100" }),
        _ => json!({}),
    })
}

struct Harness {
    _dir: tempfile::TempDir,
    host: Host,
    helper: Arc<FakeHelper>,
    events: Arc<Mutex<Option<mpsc::UnboundedSender<SlackBridgeEvent>>>>,
    engine: Arc<crate::engine::fake::FakeEngine>,
}

impl Harness {
    fn calls(&self, method: &str) -> Vec<Value> {
        self.helper
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, p)| p.clone())
            .collect()
    }

    fn emit(&self, event: SlackBridgeEvent) {
        let sender = self.events.lock().unwrap().clone().expect("helper started");
        sender.send(event).unwrap();
    }
}

async fn open_host_with(
    dir: &std::path::Path,
    script: crate::engine::fake::FakeScript,
) -> (Host, Arc<crate::engine::fake::FakeEngine>) {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let engine = Arc::new(crate::engine::fake::FakeEngine::new(script));
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        engine.clone(),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, engine)
}

async fn harness_with(script: crate::engine::fake::FakeScript) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let (host, engine) = open_host_with(dir.path(), script).await;
    let helper = Arc::new(FakeHelper {
        calls: Mutex::default(),
        answer: Mutex::new(Box::new(default_answer)),
        start_delay: Mutex::new(Duration::ZERO),
        stop_delay: Mutex::new(Duration::ZERO),
    });
    let events: Arc<Mutex<Option<mpsc::UnboundedSender<SlackBridgeEvent>>>> = Arc::default();
    let factory: TransportFactory = {
        let helper = helper.clone();
        let events = events.clone();
        Arc::new(move |tx| {
            *events.lock().unwrap() = Some(tx);
            Ok(helper.clone() as Arc<dyn SlackTransport>)
        })
    };
    install(&host, Some(factory)).expect("slack runtime opens");
    Harness {
        _dir: dir,
        host,
        helper,
        events,
        engine,
    }
}

fn configure(enabled: bool) -> SlackChannelOp {
    SlackChannelOp::Configure {
        tool_opt_ins: None,
        connection_id: None,
        enabled,
        auth_mode: SlackAuthMode::Linked,
        unlinked_runtime_mode_ceiling: goat2_contracts::RuntimeMode::ApprovalRequired,
        channel_scope: SlackChannelScope::All,
        allowed_channel_ids: Vec::new(),
        bot_bindings: Vec::new(),
        credentials: Some(SlackCredentialsInput {
            user_token: None,
            clear_user_token: false,
            app_token: Some(APP_TOKEN.into()),
            bot_token: Some(BOT_TOKEN.into()),
            signing_secret: None,
            clear_credentials: false,
        }),
    }
}

fn mention(event_id: &str, ts: &str, user: &str, lease_seq: u64) -> Value {
    json!({
        "connectionId": DEFAULT_CONNECTION_ID,
        "leaseSeq": lease_seq,
        "envelopeId": format!("env-{event_id}"),
        "isDirectMessage": false,
        "surface": "mention",
        "text": "deploy staging",
        "replyAddress": { "channelId": "C0123456789", "teamId": "T0123", "threadTs": ts },
        "dedup": {
            "eventId": event_id,
            "messageTs": ts,
            "channelId": "C0123456789",
            "userId": user,
            "teamId": "T0123",
        },
    })
}

/// Polls `probe` every 10 ms for up to 5 s; a timeout names the caller's line.
#[track_caller]
fn wait_for<T>(mut probe: impl FnMut() -> Option<T>) -> impl std::future::Future<Output = T> {
    let at = std::panic::Location::caller();
    async move {
        for _ in 0..500 {
            if let Some(found) = probe() {
                return found;
            }
            // discipline-allow: test-fixed-sleep poll interval of a bounded 5 s probe loop (moved verbatim from goat2-host-core)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("condition at {at} not reached within 5 s");
    }
}

fn held() -> FakeScript {
    FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }
}

async fn connected(script: FakeScript) -> (Harness, Arc<SlackRuntime>, u64) {
    let h = harness_with(script).await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease_seq = rt.test_running_lease(DEFAULT_CONNECTION_ID).unwrap();
    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0ALICE", "owner", 1)
        .unwrap();
    (h, rt, lease_seq)
}

fn answer_with(
    h: &Harness,
    special: impl Fn(&str, &Value) -> Option<Result<Value, SlackTransportError>> + Send + Sync + 'static,
) {
    *h.helper.answer.lock().unwrap() = Box::new(move |method, params| {
        special(method, params).unwrap_or_else(|| default_answer(method, params))
    });
}

fn slack_refusal(code: &str) -> SlackTransportError {
    SlackTransportError::Slack {
        slack_error: code.into(),
        message: format!("Slack answered {code}"),
    }
}

async fn ask_bot(
    h: &Harness,
    rt: &Arc<SlackRuntime>,
    lease_seq: u64,
    event_id: &str,
    ts: &str,
) -> ThreadId {
    let handoff = format!("h-{event_id}");
    h.emit(SlackBridgeEvent::Inbound {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        handoff_id: handoff.clone(),
        envelope: mention(event_id, ts, "U0ALICE", lease_seq),
    });
    let answer = wait_for(|| {
        h.calls("slack/inbound_result")
            .into_iter()
            .find(|p| p["handoffId"] == handoff.as_str())
    })
    .await;
    assert_eq!(answer["ok"], true, "{answer}");
    let conversation = rt
        .conversations()
        .by_key(DEFAULT_CONNECTION_ID, &format!("T0123:{CHANNEL}:{ts}"))
        .unwrap()
        .expect("conversation");
    ThreadId::new(conversation.thread_id)
}

async fn turn_of(h: &Harness, thread: &ThreadId) -> String {
    wait_for(|| h.engine.active_turn(thread)).await
}

async fn say(h: &Harness, thread: &ThreadId, item: &ItemId, text: &str) {
    let turn_id = turn_of(h, thread).await;
    assert!(h.engine.emit(
        thread,
        EngineEvent::TextDelta {
            turn_id,
            item_id: item.clone(),
            text: text.into(),
        },
    ));
}

async fn complete(h: &Harness, thread: &ThreadId, item: &ItemId, full: &str) {
    let turn_id = turn_of(h, thread).await;
    h.engine.emit(
        thread,
        EngineEvent::ItemCompleted {
            turn_id: turn_id.clone(),
            item: Box::new(assistant_item(thread, item, &turn_id, full)),
            locator: Some(EngineItemLocator {
                turn_id: turn_id.clone(),
                item_id: item.to_string(),
            }),
        },
    );
    h.engine.emit(
        thread,
        EngineEvent::TurnFinished {
            turn_id,
            outcome: TurnOutcome::Done,
        },
    );
}

fn posts_of(h: &Harness, text: &str) -> usize {
    h.calls("slack/post")
        .iter()
        .filter(|p| p["text"] == text)
        .count()
}

fn lines(h: &Harness, thread: &ThreadId) -> Vec<goat2_contracts::LogLine> {
    h.host.store().read_after(thread, 0).unwrap()
}

fn scanned_past(rt: &SlackRuntime, thread: &ThreadId, seq: u64) -> bool {
    rt.conversations()
        .by_thread(thread.as_str())
        .unwrap()
        .is_some_and(|c| c.notified_seq >= seq)
}

async fn stream_answer(h: &Harness, thread: &ThreadId, item: &str, head: &str, tail: &str) -> u64 {
    let item = ItemId::new(item);
    let full = format!("{head}{tail}");
    let (starts, stops) = (
        h.calls("slack/stream_start").len(),
        h.calls("slack/stream_stop").len(),
    );
    say(h, thread, &item, head).await;
    wait_for(|| (h.calls("slack/stream_start").len() > starts).then_some(())).await;
    say(h, thread, &item, tail).await;
    complete(h, thread, &item, &full).await;
    wait_for(|| (h.calls("slack/stream_stop").len() > stops).then_some(())).await;
    wait_for(|| {
        lines(h, thread).into_iter().find_map(|l| match l.event {
            LogEvent::UserNotified(ref n) if n.text == full => Some(l.seq),
            _ => None,
        })
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_falls_back_to_an_eyes_reaction_and_settles_when_the_run_ends() {
    let (h, rt, lease_seq) = connected(held()).await;
    answer_with(&h, |method, _| {
        (method == "slack/set_status").then(|| Err(slack_refusal("not_allowed")))
    });
    let root = "1700000400.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvStatus1", root).await;

    let added = wait_for(|| {
        h.calls("slack/react")
            .into_iter()
            .find(|p| p["action"] == "add")
    })
    .await;
    assert_eq!(added["name"], "eyes");
    assert_eq!(added["timestamp"], root);
    assert_eq!(added["channelId"], CHANNEL);
    assert_eq!(added["leaseSeq"], lease_seq);
    let statuses = h.calls("slack/set_status");
    assert_eq!(statuses.len(), 2, "{statuses:?}");
    assert_eq!(statuses[0]["mode"], "agent");
    assert_eq!(statuses[0]["status"], "processing");
    assert_eq!(statuses[0]["threadTs"], root);
    assert_eq!(statuses[1]["mode"], "assistant");
    assert_eq!(statuses[1]["threadTs"], root);
    assert_eq!(statuses[1]["loadingMessages"], json!(LOADING_MESSAGES));
    assert!(matches!(rt.test_shown(thread.as_str()), Shown::Eyes { .. }));

    turn_of(&h, &thread).await;
    assert!(h.engine.finish_turn(&thread, "Staging is deployed."));
    let removed = wait_for(|| {
        h.calls("slack/react")
            .into_iter()
            .find(|p| p["action"] == "remove")
    })
    .await;
    assert_eq!(removed["name"], "eyes");
    assert_eq!(removed["timestamp"], root);
    // A status that failed never holds back the reply.
    let post = wait_for(|| {
        h.calls("slack/post")
            .into_iter()
            .find(|p| p["text"] == "Staging is deployed.")
    })
    .await;
    assert_eq!(post["useMarkdownBlock"], true);
    assert_eq!(post["replyAddress"]["threadTs"], root);
    wait_for(|| (rt.test_shown(thread.as_str()) == Shown::Idle).then_some(())).await;
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streamed_text_goes_out_once_and_other_bubbles_still_use_the_outbox() {
    let (h, rt, lease_seq) = connected(held()).await;
    answer_with(&h, |method, _| match method {
        "slack/stream_start" => Some(Ok(
            json!({ "channelId": CHANNEL, "ts": "1700000600.000100", "expiresAtMs": 1 }),
        )),
        "slack/stream_append" | "slack/stream_stop" => Some(Ok(json!({ "ok": true }))),
        _ => None,
    });
    let root = "1700000500.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvStream1", root).await;
    let item = ItemId::new("item-stream-1");

    say(&h, &thread, &item, "Deploying staging. ").await;
    let start = wait_for(|| h.calls("slack/stream_start").into_iter().next()).await;
    assert_eq!(start["markdownText"], "Deploying staging. ");
    assert_eq!(start["channelId"], CHANNEL);
    assert_eq!(start["threadTs"], root);
    // A channel stream names the person it answers; the main bot posts under its own name.
    assert_eq!(start["recipientTeamId"], "T0123");
    assert_eq!(start["recipientUserId"], "U0ALICE");
    assert!(start.get("username").is_none());

    // Two deltas inside one window are one append.
    say(&h, &thread, &item, "All checks ").await;
    say(&h, &thread, &item, "pass.").await;
    let append = wait_for(|| h.calls("slack/stream_append").into_iter().next()).await;
    assert_eq!(append["markdownText"], "All checks pass.");
    assert_eq!(append["ts"], "1700000600.000100");

    let full = "Deploying staging. All checks pass.";
    complete(&h, &thread, &item, full).await;
    let stop = wait_for(|| h.calls("slack/stream_stop").into_iter().next()).await;
    assert_eq!(stop["ts"], "1700000600.000100");
    assert_eq!(
        h.calls("slack/stream_append").len(),
        1,
        "nothing was left to append"
    );

    // The run's result repeats the streamed answer: the outbox scan passes it without a post.
    let result_seq = wait_for(|| {
        lines(&h, &thread).into_iter().find_map(|l| match l.event {
            LogEvent::UserNotified(ref n) if n.kind == NotifyKind::Result && n.text == full => {
                Some(l.seq)
            }
            _ => None,
        })
    })
    .await;
    wait_for(|| scanned_past(&rt, &thread, result_seq).then_some(())).await;
    flush_once(&rt, DEFAULT_CONNECTION_ID, lease_seq).await;
    assert_eq!(
        posts_of(&h, full),
        0,
        "the streamed answer is never posted again"
    );
    assert!(
        rt.manager()
            .outbox()
            .list_by_connection(DEFAULT_CONNECTION_ID)
            .unwrap()
            .iter()
            .all(|row| row.text != full)
    );

    // A separate bubble (a draft, a worker's report) still goes through the outbox.
    h.host
        .append(
            &thread,
            vec![LogEvent::UserNotified(UserNotified {
                stall: None,
                run_id: None,
                kind: NotifyKind::Result,
                text: "Here is the draft.".into(),
                source: None,
            })],
        )
        .unwrap();
    scan_thread(&h.host, &rt, thread.as_str()).await;
    flush_once(&rt, DEFAULT_CONNECTION_ID, lease_seq).await;
    wait_for(|| (posts_of(&h, "Here is the draft.") == 1).then_some(())).await;
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stream_slack_refuses_falls_back_to_the_outbox() {
    let (h, rt, lease_seq) = connected(held()).await;
    answer_with(&h, |method, _| {
        (method == "slack/stream_start").then(|| Err(slack_refusal("not_allowed")))
    });
    let thread = ask_bot(&h, &rt, lease_seq, "EvStream2", "1700000510.000100").await;
    let item = ItemId::new("item-stream-2");
    say(&h, &thread, &item, "Looking into it. ").await;
    wait_for(|| h.calls("slack/stream_start").into_iter().next()).await;
    let full = "Looking into it. The build is green.";
    complete(&h, &thread, &item, full).await;
    let post = wait_for(|| {
        h.calls("slack/post")
            .into_iter()
            .find(|p| p["text"] == full)
    })
    .await;
    assert_eq!(post["useMarkdownBlock"], true);
    assert!(h.calls("slack/stream_stop").is_empty());
    assert!(
        !rt.test_stream_ok(DEFAULT_CONNECTION_ID),
        "the workspace is not asked to stream again"
    );
    // Still exactly one post once the outbox settled.
    wait_for(|| {
        rt.manager()
            .outbox()
            .list_by_connection(DEFAULT_CONNECTION_ID)
            .unwrap()
            .into_iter()
            .find(|r| r.text == full && r.status == SlackOutboxStatus::Delivered)
    })
    .await;
    assert_eq!(posts_of(&h, full), 1);
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_stream_record_tracks_confirmed_text_and_precedes_the_stop() {
    let (h, rt, lease_seq) = connected(held()).await;
    let store = rt.conversations().clone();
    let watched: Arc<Mutex<Option<String>>> = Arc::default();
    let recorded_before_stop: Arc<Mutex<Vec<bool>>> = Arc::default();
    let saved_before_append: Arc<Mutex<Vec<bool>>> = Arc::default();
    let refuse_appends = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let store = store.clone();
        let (watched, seen, saved, refuse) = (
            watched.clone(),
            recorded_before_stop.clone(),
            saved_before_append.clone(),
            refuse_appends.clone(),
        );
        answer_with(&h, move |method, params| {
            let thread = watched.lock().unwrap().clone().unwrap_or_default();
            let records = store.streamed(&thread).unwrap();
            match method {
                "slack/stream_start" => Some(Ok(
                    json!({ "channelId": CHANNEL, "ts": "1700001400.000100" }),
                )),
                "slack/stream_append" => {
                    // The text about to go out is on disk, not yet counted as shown.
                    let part = params["markdownText"].as_str().unwrap_or_default();
                    saved.lock().unwrap().push(records.last().is_some_and(|r| {
                        r.text.ends_with(part) && r.shown_len + part.len() == r.text.len()
                    }));
                    Some(if refuse.load(std::sync::atomic::Ordering::SeqCst) {
                        Err(slack_refusal("message_not_found"))
                    } else {
                        Ok(json!({ "ok": true }))
                    })
                }
                "slack/stream_stop" => {
                    seen.lock().unwrap().push(!records.is_empty());
                    // The helper timed out holding the stop: its outcome is unknown.
                    Some(Err(SlackTransportError::Timeout(Duration::from_secs(20))))
                }
                _ => None,
            }
        });
    }

    let first = ask_bot(&h, &rt, lease_seq, "EvStop1x", "1700001410.000100").await;
    *watched.lock().unwrap() = Some(first.as_str().to_owned());
    let full = "Checked. Unknown stop.";
    let seq = stream_answer(&h, &first, "item-unknown", "Checked. ", "Unknown stop.").await;
    wait_for(|| scanned_past(&rt, &first, seq).then_some(())).await;
    flush_once(&rt, DEFAULT_CONNECTION_ID, lease_seq).await;
    assert_eq!(
        posts_of(&h, full),
        0,
        "a confirmed answer is not posted again"
    );
    let tail = h
        .calls("slack/stream_append")
        .pop()
        .expect("the tail was appended");
    assert_eq!(tail["markdownText"], "Unknown stop.");

    refuse_appends.store(true, std::sync::atomic::Ordering::SeqCst);
    let second = ask_bot(&h, &rt, lease_seq, "EvStop2x", "1700001420.000100").await;
    *watched.lock().unwrap() = Some(second.as_str().to_owned());
    stream_answer(&h, &second, "item-refused", "Checked. ", "Refused tail.").await;
    wait_for(|| (posts_of(&h, "Refused tail.") == 1).then_some(())).await;
    assert_eq!(
        posts_of(&h, "Checked. Refused tail."),
        0,
        "the confirmed head is not repeated"
    );

    assert_eq!(*recorded_before_stop.lock().unwrap(), [true, true]);
    let saved = saved_before_append.lock().unwrap().clone();
    assert!(!saved.is_empty() && saved.iter().all(|s| *s), "{saved:?}");
    assert!(store.streamed(first.as_str()).unwrap().is_empty());
    assert!(store.streamed(second.as_str()).unwrap().is_empty());
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sota7a_r2_unlinked_slack_preserves_instructions_without_personal_context() {
    let h = harness_with(crate::engine::fake::FakeScript {
        auto_finish: false,
        ..Default::default()
    })
    .await;
    let main = h
        .host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.bot_id.as_str() == "goat")
        .unwrap();
    crate::bot::registry::update_bot(&h.host, &main.bot_id, |bot| {
        bot.instructions = Some("SLACK_CONFIGURED_BOT_INSTRUCTION".into());
    })
    .unwrap();
    let path = crate::bot::notes::v2_notes_path(h._dir.path(), main.bot_id.as_str());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "## Current\n- SLACK_PRIVATE_NOTE_SENTINEL\n").unwrap();
    let private_input: goat2_contracts::InputAccepted = serde_json::from_value(json!({
        "inputId":"private-main-input", "from":{"kind":"user"}, "mode":"followup",
        "text":"SLACK_PRIVATE_CONVERSATION_SENTINEL", "clientRequestId":"private-main-input"
    }))
    .unwrap();
    h.host
        .append(
            &main.session_thread_id,
            vec![LogEvent::InputAccepted(private_input)],
        )
        .unwrap();
    h.host.memory().rebuild_index().await.unwrap();
    h.host
        .test_upsert_mcp_server(
            "private-server",
            goat2_contracts::McpServerInput::Stdio {
                enabled: true,
                command: "private-server".into(),
                args: vec![],
                env: std::collections::BTreeMap::from([(
                    "API_KEY".into(),
                    goat2_contracts::McpSecretInput::Value {
                        value: "SLACK_PRIVATE_MCP_SENTINEL".into(),
                    },
                )]),
            },
        )
        .unwrap();
    let mut config = configure(true);
    if let SlackChannelOp::Configure { auth_mode, .. } = &mut config {
        *auth_mode = SlackAuthMode::Workspace;
    }
    handle_command(&h.host, config).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease_seq = rt.test_running_lease(DEFAULT_CONNECTION_ID).unwrap();
    let ts = "1700000200.000900";
    h.emit(SlackBridgeEvent::Inbound {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        handoff_id: "h-private".into(),
        envelope: mention("EvPrivate", ts, "U0STRANGER", lease_seq),
    });
    let ack = wait_for(|| {
        h.calls("slack/inbound_result")
            .into_iter()
            .find(|p| p["handoffId"] == "h-private")
    })
    .await;
    assert_eq!(ack["ok"], true, "{ack}");
    let conversation = rt
        .conversations()
        .by_key(
            DEFAULT_CONNECTION_ID,
            &format!("T0123:C0123456789:{ts}:unlinked:U0STRANGER"),
        )
        .unwrap()
        .unwrap();
    let thread = goat2_contracts::ThreadId::new(conversation.thread_id);
    wait_for(|| h.engine.active_turn(&thread)).await;
    let instructions = h.engine.start_instructions();
    let sent = h.engine.turn_inputs(&thread);
    let text = format!("{instructions:?} {sent:?}");
    for needle in [
        DEFAULT_CONNECTION_ID,
        "T0123",
        CHANNEL,
        "Acme",
        "GOAT `slack.*` first",
        "separate Codex personal connector",
    ] {
        assert!(
            text.contains(needle),
            "missing Slack session provenance {needle}"
        );
    }
    assert!(
        !text.contains("SLACK_PRIVATE_NOTE_SENTINEL"),
        "unlinked Slack received bot-local notes"
    );
    assert!(
        text.contains("SLACK_CONFIGURED_BOT_INSTRUCTION"),
        "unlinked Slack lost configured bot instructions"
    );
    assert!(
        !text.contains("SLACK_PRIVATE_CONVERSATION_SENTINEL"),
        "unlinked Slack received main-bot conversation history"
    );
    assert!(
        h.engine
            .start_external_mcp_servers()
            .iter()
            .all(|servers| servers.is_empty()),
        "unlinked Slack received the owner's configured external MCP servers"
    );
    assert!(h.engine.finish_turn(&thread, "done"));
    wait_for(|| h.engine.active_turn(&thread).is_none().then_some(())).await;
    let parent_card = h.host.store().card(&thread).unwrap();
    let worker = crate::core::commands::create_thread(
        &h.host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            side_chat_of: None,
            title: "restricted worker".into(),
            bot_id: None,
            parent: Some(goat2_contracts::ParentRef {
                thread_id: thread.clone(),
                by_item_id: goat2_contracts::ItemId::new("restricted-worker"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            engine: parent_card.engine,
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;
    let frame = serde_json::from_value(json!({"type":"send_input", "reqId":"restricted-worker", "clientRequestId":"restricted-worker", "threadId":worker, "text":"worker task", "mode":"followup"})).unwrap();
    h.host.command(frame).await.unwrap();
    wait_for(|| h.engine.active_turn(&worker)).await;
    let worker_text = format!("{:?}", h.engine.turn_inputs(&worker));
    assert!(
        worker_text.contains("SLACK_CONFIGURED_BOT_INSTRUCTION"),
        "restricted worker lost configured bot instructions"
    );
    assert!(
        worker_text.contains("as worker thread")
            && worker_text.contains("Leave the bot's notes unchanged"),
        "restricted worker lost its worker rules"
    );
    assert!(!worker_text.contains("SLACK_PRIVATE_NOTE_SENTINEL"));
    assert!(!worker_text.contains("SLACK_PRIVATE_CONVERSATION_SENTINEL"));
    assert!(h.engine.finish_turn(&worker, "done"));
    wait_for(|| h.engine.active_turn(&worker).is_none().then_some(())).await;
    // A linked local-owner surface still receives its bot-local context and configured tools.
    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0ALICE", "owner", 1)
        .unwrap();
    let linked_ts = "1700000200.001000";
    h.emit(SlackBridgeEvent::Inbound {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        handoff_id: "h-linked-control".into(),
        envelope: mention("EvLinkedControl", linked_ts, "U0ALICE", lease_seq),
    });
    wait_for(|| {
        h.calls("slack/inbound_result")
            .into_iter()
            .find(|p| p["handoffId"] == "h-linked-control")
    })
    .await;
    let linked = rt
        .conversations()
        .by_key(
            DEFAULT_CONNECTION_ID,
            &format!("T0123:C0123456789:{linked_ts}"),
        )
        .unwrap()
        .unwrap();
    let linked_thread = goat2_contracts::ThreadId::new(linked.thread_id);
    wait_for(|| h.engine.active_turn(&linked_thread)).await;
    assert!(crate::bot::capabilities::test_personal_memory_access(
        &h.host,
        &linked_thread
    ));
    let start_index = h
        .engine
        .calls()
        .iter()
        .filter_map(|call| match call {
            crate::engine::fake::FakeCall::Start { thread_id, .. } => {
                Some(thread_id == &linked_thread)
            }
            _ => None,
        })
        .position(|matches| matches)
        .unwrap();
    let instructions = h.engine.start_instructions();
    let linked_text = format!(
        "{:?} {:?}",
        instructions[start_index],
        h.engine.turn_inputs(&linked_thread)
    );
    assert!(
        linked_text.contains("SLACK_PRIVATE_NOTE_SENTINEL"),
        "linked bot-local notes should remain available"
    );
    assert!(
        !h.engine.start_external_mcp_servers()[start_index].is_empty(),
        "linked owner tools should remain available"
    );
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streamed_no_reply_placeholder_never_starts_slack_stream_and_diverged_prefix_does() {
    let (h, rt, lease_seq) = connected(held()).await;
    answer_with(&h, |method, _| match method {
        "slack/stream_start" => Some(Ok(
            json!({ "channelId": CHANNEL, "ts": "1700000900.000100", "expiresAtMs": 1 }),
        )),
        "slack/stream_append" | "slack/stream_stop" => Some(Ok(json!({ "ok": true }))),
        _ => None,
    });
    let root = "1700000800.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvStreamNoReply", root).await;

    // Chunked NO_REPLY must not open a Slack stream even after Slack's 400ms coalesce window fires.
    let no_reply_item = ItemId::new("item-nr-1");
    say(&h, &thread, &no_reply_item, "NO").await;
    say(&h, &thread, &no_reply_item, "_REPLY").await;
    // discipline-allow: test-fixed-sleep wait past Slack's 400ms COALESCE timer to prove no slack/stream_start fires while held
    tokio::time::sleep(Duration::from_millis(550)).await;
    assert!(
        h.calls("slack/stream_start").is_empty(),
        "held NO_REPLY must not start a Slack stream after coalesce tick: {:?}",
        h.calls("slack/stream_start")
    );
    h.host.stream_done(&thread, &no_reply_item);

    // Diverging prefix on the next item stays held across a coalesce tick, then opens a Slack
    // stream with the full buffered text once it diverges.
    let real_item = ItemId::new("item-nr-2");
    say(&h, &thread, &real_item, "NO").await;
    // discipline-allow: test-fixed-sleep wait past Slack's 400ms COALESCE timer to prove held prefix does not start a stream
    tokio::time::sleep(Duration::from_millis(550)).await;
    assert!(
        h.calls("slack/stream_start").is_empty(),
        "held prefix 'NO' must not start a Slack stream before divergence: {:?}",
        h.calls("slack/stream_start")
    );
    say(&h, &thread, &real_item, "_PROBLEM, checking.").await;
    let start = wait_for(|| h.calls("slack/stream_start").into_iter().next()).await;
    assert_eq!(start["markdownText"], "NO_PROBLEM, checking.");
    assert_eq!(
        h.calls("slack/stream_start").len(),
        1,
        "NO_REPLY must never open a Slack stream"
    );
    complete(&h, &thread, &real_item, "NO_PROBLEM, checking.").await;
    wait_for(|| h.calls("slack/stream_stop").into_iter().next()).await;
    h.host.shutdown().await;
}

/// Verifier findings on #6384: a reply that opens with NO_REPLY and an echoed watchdog prompt
/// before its answer opens the Slack stream with the answer only, and an echo with nothing after
/// it (a GOAT wake after a space, or more than 16 KiB) never opens one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leaked_turn_echo_never_reaches_a_slack_stream() {
    let (h, rt, lease_seq) = connected(held()).await;
    answer_with(&h, |method, _| match method {
        "slack/stream_start" => Some(Ok(
            json!({ "channelId": CHANNEL, "ts": "1700000901.000100", "expiresAtMs": 1 }),
        )),
        "slack/stream_append" | "slack/stream_stop" => Some(Ok(json!({ "ok": true }))),
        _ => None,
    });
    let root = "1700000801.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvStreamEcho", root).await;

    let silent = ItemId::new("item-echo-1");
    let spaced = "NO_REPLY\n<USER_REQUEST> [GOAT watchdog: STALLED] internal</USER_REQUEST>";
    for ch in spaced.chars() {
        say(&h, &thread, &silent, &ch.to_string()).await;
    }
    say(
        &h,
        &thread,
        &silent,
        &format!(
            "\n<USER_REQUEST>\n[GOAT watchdog: STALLED] {}",
            "x".repeat(17 * 1024)
        ),
    )
    .await;
    // discipline-allow: test-fixed-sleep wait past Slack's 400ms COALESCE timer to prove no slack/stream_start fires while held
    tokio::time::sleep(Duration::from_millis(550)).await;
    assert!(
        h.calls("slack/stream_start").is_empty(),
        "an echo must not start a Slack stream: {:?}",
        h.calls("slack/stream_start")
    );
    h.host.stream_done(&thread, &silent);

    let answered = ItemId::new("item-echo-2");
    say(
        &h,
        &thread,
        &answered,
        "NO_REPLY\n<USER_REQUEST>\n[GOAT watchdog: STALLED] internal\n",
    )
    .await;
    say(
        &h,
        &thread,
        &answered,
        "</USER_REQUEST>\nThe result is ready.",
    )
    .await;
    let start = wait_for(|| h.calls("slack/stream_start").into_iter().next()).await;
    assert_eq!(start["markdownText"], "The result is ready.");
    complete(
        &h,
        &thread,
        &answered,
        "NO_REPLY\n<USER_REQUEST>\n[GOAT watchdog: STALLED] internal\n</USER_REQUEST>\nThe result is ready.",
    )
    .await;
    wait_for(|| h.calls("slack/stream_stop").into_iter().next()).await;
    for call in h.calls("slack/stream_append") {
        assert!(
            !call["markdownText"]
                .as_str()
                .unwrap_or_default()
                .contains("watchdog"),
            "{call:?}"
        );
    }
    h.host.shutdown().await;
}
