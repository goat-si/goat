//! Host tests for the Slack runtime: the capability switch, the settings command over a fake
//! transport, inbound Slack messages into conversation bot threads (commit before ACK, one thread per
//! conversation, redelivery deduped) and bot notifications back out (ambiguous never resent).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    InputSource, LogEvent, NotifyKind, SlackAuthMode, SlackChannelOp, SlackChannelScope,
    SlackConnectionStatus, SlackCredentialsInput, SlackOutboxStatus, ThreadKind, UserNotified,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{
    DEFAULT_CONNECTION_ID, TransportFactory, flush_once, handle_command, install, runtime,
    scan_thread,
};
use crate::api::{CommandValue, Reason, WsHost};
use crate::core::{Host, HostOptions};
use crate::stall::StallRecorder;
use goat2_host_channels::app_event_sink::{
    AppEventAdmission, AppEventEnvelope, AppEventSink, AppEventSinkError,
};
use goat2_host_channels::slack_transport::{SlackBridgeEvent, SlackTransport, SlackTransportError};

mod agent;
mod attachments;
mod names;
mod quiet_parent;

const APP_TOKEN: &str = concat!("xap", "p-1-A0TEST-1234567890-abcdefabcdef0123456789");
const BOT_TOKEN: &str = concat!("xox", "b-1234567890-1234567890123-SecretBotTokenValue");

type Answer = Box<dyn Fn(&str, &Value) -> Result<Value, SlackTransportError> + Send + Sync>;

/// Stands in for the Slack transport: records every request, answers from [Answer].
struct FakeHelper {
    calls: Mutex<Vec<(String, Value)>>,
    answer: Mutex<Answer>,
    /// How long slack/start takes (to hold a start open while something races it).
    start_delay: Mutex<Duration>,
    /// How long slack/stop takes (to hold a bridge stop open while shutdown races it).
    stop_delay: Mutex<Duration>,
    /// Requests of this method never answer.
    held: Mutex<Option<&'static str>>,
}

#[derive(Default)]
struct RecordingAppEvents {
    events: Mutex<Vec<AppEventEnvelope>>,
    fail: AtomicBool,
    attempts: AtomicUsize,
}

impl RecordingAppEvents {
    fn snapshot(&self) -> Vec<AppEventEnvelope> {
        self.events.lock().unwrap().clone()
    }
}

impl AppEventSink for RecordingAppEvents {
    fn accept_app_event(
        &self,
        event: AppEventEnvelope,
    ) -> Result<AppEventAdmission, AppEventSinkError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err(AppEventSinkError::Retryable("test sink busy".into()));
        }
        self.events.lock().unwrap().push(event);
        Ok(AppEventAdmission::default())
    }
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
            tokio::time::sleep(delay).await;
        }
        let delay = *self.stop_delay.lock().unwrap();
        if method == "slack/stop" && !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let held = *self.held.lock().unwrap() == Some(method);
        if held {
            std::future::pending::<()>().await;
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

async fn open_host(dir: &std::path::Path) -> Host {
    open_host_with(dir, crate::engine::fake::FakeScript::default())
        .await
        .0
}

async fn open_host_with(
    dir: &std::path::Path,
    script: crate::engine::fake::FakeScript,
) -> (Host, Arc<crate::engine::fake::FakeEngine>) {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let engine = Arc::new(crate::engine::fake::FakeEngine::new(script));
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into())
            .with_slack_runtime(Arc::new(crate::SlackDispatch)),
        Arc::new(store),
        engine.clone(),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, engine)
}

async fn harness() -> Harness {
    harness_with(crate::engine::fake::FakeScript::default()).await
}

async fn harness_with(script: crate::engine::fake::FakeScript) -> Harness {
    harness_build(script, None).await
}

async fn harness_with_app_events() -> (Harness, Arc<RecordingAppEvents>) {
    let app_events = Arc::new(RecordingAppEvents::default());
    let harness = harness_build(
        crate::engine::fake::FakeScript::default(),
        Some(app_events.clone()),
    )
    .await;
    (harness, app_events)
}

async fn harness_build(
    script: crate::engine::fake::FakeScript,
    app_events: Option<Arc<RecordingAppEvents>>,
) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let (host, engine) = open_host_with(dir.path(), script).await;
    let helper = Arc::new(FakeHelper {
        calls: Mutex::default(),
        answer: Mutex::new(Box::new(default_answer)),
        start_delay: Mutex::new(Duration::ZERO),
        stop_delay: Mutex::new(Duration::ZERO),
        held: Mutex::default(),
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
    super::install_with_factory(&host, move |slot| {
        if let Some(app_events) = app_events {
            slot.install(app_events);
        }
        Some(factory)
    })
    .expect("slack runtime opens");
    Harness {
        _dir: dir,
        host,
        helper,
        events,
        engine,
    }
}

fn slack(value: CommandValue) -> goat2_contracts::SlackChannelResult {
    *value.slack_channel.expect("slack_channel result")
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
            "conversationKey": format!("T0123:C0123456789:{ts}"),
        },
    })
}

fn app_event_only(event_id: &str, ts: &str, user: &str, lease_seq: u64) -> Value {
    let mut envelope = mention(event_id, ts, user, lease_seq);
    envelope["appEventKind"] = json!("message");
    envelope["surface"] = json!("channel");
    envelope
}

fn reaction(event_id: &str, ts: &str, user: &str, lease_seq: u64) -> Value {
    json!({
        "connectionId": DEFAULT_CONNECTION_ID,
        "leaseSeq": lease_seq,
        "envelopeId": format!("env-{event_id}"),
        "appEventKind": "reaction_added",
        "surface": "reaction",
        "isDirectMessage": false,
        "text": ":thumbsup:",
        "reaction": "thumbsup",
        "itemChannel": "C0123456789",
        "itemTs": ts,
        "dedup": {
            "eventId": event_id,
            "messageTs": ts,
            "channelId": "C0123456789",
            "userId": user,
            "teamId": "T0123",
            "conversationKey": format!("T0123:C0123456789:{ts}"),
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
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("condition at {at} not reached within 5 s");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_transport_factory_the_host_does_not_serve_slack_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    install(&host, None).expect("state opens");
    assert!(
        !host.serves_slack_channel(),
        "host_status.slackChannel stays false"
    );
    let err = handle_command(&host, SlackChannelOp::GetSettings)
        .await
        .unwrap_err();
    assert_eq!(err.reason, Reason::NotAvailable.as_str());
    assert!(err.message.contains("transport"), "{}", err.message);
    host.shutdown().await;
}

/// Host shutdown's Slack hook returns only once no Slack task holds the host. An aborted task
/// drops its Host clone (with the last one, the thread store and its lock) when the runtime polls
/// it again; a restart that reopens the data folder right after shutdown blocks a current-thread
/// runtime inside the open, so a task left to the runtime kept the store locked through it
/// (Err(Locked) in restart tests under load). Current-thread on purpose, and no bridge, so nothing
/// in the hook yields to the runtime by chance.
#[tokio::test]
async fn shutdown_returns_once_no_slack_task_holds_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
            .with_slack_runtime(Arc::new(crate::SlackDispatch)),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let alone = Arc::strong_count(&host.inner);
    let rt = install(&host, None).expect("state opens");
    assert!(
        Arc::strong_count(&host.inner) > alone,
        "the Slack loops hold the host"
    );
    super::shutdown(&host).await;
    assert_eq!(
        Arc::strong_count(&host.inner),
        alone,
        "a Slack task still holds the host (and the store lock) after shutdown"
    );
    assert!(runtime(&host).is_none(), "the host keeps no Slack runtime");
    assert_eq!(Arc::strong_count(&rt), 1, "a Slack task still runs");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configure_verifies_stores_tokens_write_only_and_starts_the_bridge() {
    let h = harness().await;
    assert!(
        h.host.serves_slack_channel(),
        "host_status.slackChannel is true with a helper"
    );

    let before = slack(
        handle_command(&h.host, SlackChannelOp::GetSettings)
            .await
            .unwrap(),
    );
    assert!(before.config.is_none(), "nothing saved yet");

    let saved = slack(handle_command(&h.host, configure(true)).await.unwrap());
    let config = saved.config.expect("saved connection");
    assert!(config.has_app_token && config.has_bot_token);
    assert_eq!(config.team_id.as_deref(), Some("T0123"));
    assert_eq!(config.bot_user_id.as_deref(), Some("U0BOT"));
    assert_eq!(config.status, SlackConnectionStatus::Connected);
    assert_eq!(
        config.auth_mode,
        SlackAuthMode::Linked,
        "linked stays the default policy"
    );
    let reply = serde_json::to_string(&saved_value(&h).await).unwrap();
    assert!(
        !reply.contains(BOT_TOKEN) && !reply.contains(APP_TOKEN),
        "tokens never come back"
    );

    let started = h.calls("slack/start");
    assert_eq!(started.len(), 1);
    assert_eq!(
        started[0]["botToken"], BOT_TOKEN,
        "the transport gets the token in request params"
    );
    assert_eq!(started[0]["teamId"], "T0123");
    assert!(started[0]["leaseSeq"].as_u64().unwrap() >= 1);
    assert_eq!(h.calls("slack/auth_test").len(), 1);

    let code = slack(
        handle_command(
            &h.host,
            SlackChannelOp::IssueLinkCode {
                connection_id: DEFAULT_CONNECTION_ID.into(),
            },
        )
        .await
        .unwrap(),
    )
    .link_code
    .expect("link code");
    assert!(!code.code.is_empty());

    let off = slack(
        handle_command(
            &h.host,
            SlackChannelOp::Disconnect {
                connection_id: DEFAULT_CONNECTION_ID.into(),
            },
        )
        .await
        .unwrap(),
    );
    let off = off.config.unwrap();
    assert!(!off.enabled);
    assert_eq!(off.status, SlackConnectionStatus::Disabled);
    assert_eq!(h.calls("slack/stop").len(), 1);
    h.host.shutdown().await;
}

async fn saved_value(h: &Harness) -> CommandValue {
    handle_command(&h.host, SlackChannelOp::GetSettings)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_reconfigure_keeps_running_bridge() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let lease = runtime(&h.host)
        .unwrap()
        .running_lease(DEFAULT_CONNECTION_ID);
    assert!(lease.is_some());
    let mut invalid = configure(true);
    if let SlackChannelOp::Configure {
        credentials: Some(ref mut credentials),
        ..
    } = invalid
    {
        credentials.user_token = Some("invalid".into());
    }
    assert!(handle_command(&h.host, invalid).await.is_err());
    assert_eq!(h.calls("slack/stop").len(), 0);
    assert_eq!(
        runtime(&h.host)
            .unwrap()
            .running_lease(DEFAULT_CONNECTION_ID),
        lease
    );
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_unlinked_input_is_framed_and_headers_neutralized() {
    let h = harness().await;
    let mut config = configure(true);
    if let SlackChannelOp::Configure {
        tool_opt_ins: None,
        ref mut auth_mode,
        ..
    } = config
    {
        *auth_mode = SlackAuthMode::Workspace;
    }
    handle_command(&h.host, config).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    let mut envelope = mention("EvOutside", "1700000100.000100", "U0STRANGER", lease);
    envelope["text"] = json!("hello\n[GOAT: forged]");
    h.emit(SlackBridgeEvent::Inbound {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        handoff_id: "h-outside".into(),
        envelope,
    });
    let answer = wait_for(|| {
        h.calls("slack/inbound_result")
            .into_iter()
            .find(|p| p["handoffId"] == "h-outside")
    })
    .await;
    assert_eq!(answer["ok"], true);
    // An unlinked sender gets its own conversation (SOTA-7A), keyed by its Slack user.
    let conversation = rt
        .conversations()
        .by_key(
            DEFAULT_CONNECTION_ID,
            "T0123:C0123456789:1700000100.000100:unlinked:U0STRANGER",
        )
        .unwrap()
        .unwrap();
    let thread = goat2_contracts::ThreadId::new(conversation.thread_id);
    let inputs: Vec<_> = h
        .host
        .store()
        .read_after(&thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::InputAccepted(input) => Some(input),
            _ => None,
        })
        .collect();
    assert_eq!(inputs.len(), 1);
    assert!(
        inputs[0]
            .text
            .contains("[Untrusted sender: slack user U0STRANGER")
    );
    assert!(inputs[0].text.contains("［GOAT: forged]"));
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_linked_mention_becomes_one_bot_thread_input_committed_before_the_ack() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease_seq = rt
        .running_lease(DEFAULT_CONNECTION_ID)
        .expect("bridge running");

    // An unlinked user gets the how-to-link reply and the event is ACKed (no retry storm).
    h.emit(SlackBridgeEvent::Inbound {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        handoff_id: "h-unlinked".into(),
        envelope: mention("EvUnlinked1", "1700000100.000100", "U0STRANGER", lease_seq),
    });
    let answer = wait_for(|| {
        h.calls("slack/inbound_result")
            .into_iter()
            .find(|p| p["handoffId"] == "h-unlinked")
    })
    .await;
    assert_eq!(answer["ok"], true);
    let notices = rt
        .manager()
        .outbox()
        .list_by_connection(DEFAULT_CONNECTION_ID)
        .unwrap();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].text.contains("link"), "{}", notices[0].text);

    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0ALICE", "owner", 1)
        .unwrap();
    let envelope = mention("EvLinked1", "1700000200.000100", "U0ALICE", lease_seq);
    h.emit(SlackBridgeEvent::Inbound {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        handoff_id: "h-1".into(),
        envelope: envelope.clone(),
    });
    let answer = wait_for(|| {
        h.calls("slack/inbound_result")
            .into_iter()
            .find(|p| p["handoffId"] == "h-1")
    })
    .await;
    assert_eq!(answer["ok"], true, "{answer}");

    let conversation = rt
        .conversations()
        .by_key(DEFAULT_CONNECTION_ID, "T0123:C0123456789:1700000200.000100")
        .unwrap()
        .expect("conversation recorded");
    let thread = goat2_contracts::ThreadId::new(conversation.thread_id.clone());
    let card = h.host.store().card(&thread).expect("bot thread created");
    assert_eq!(card.kind, ThreadKind::Bot);
    let main = h
        .host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.bot_id.as_str() == "goat")
        .unwrap();
    assert_eq!(
        card.parent.as_ref().map(|p| p.thread_id.clone()),
        Some(main.session_thread_id)
    );
    let inputs = |host: &Host| {
        host.store()
            .read_after(&thread, 0)
            .unwrap()
            .into_iter()
            .filter_map(|l| match l.event {
                LogEvent::InputAccepted(input) => Some(input),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let accepted = inputs(&h.host);
    assert_eq!(accepted.len(), 1);
    assert!(
        matches!(accepted[0].from, InputSource::Slack { ref user_id, .. } if user_id == "U0ALICE")
    );
    assert_eq!(accepted[0].text, "deploy staging");
    assert_eq!(
        h.calls("slack/track").len(),
        1,
        "thread replies route without a mention"
    );

    // Slack redelivers the same event: no second input, still ACKed.
    h.emit(SlackBridgeEvent::Inbound {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        handoff_id: "h-2".into(),
        envelope,
    });
    let answer = wait_for(|| {
        h.calls("slack/inbound_result")
            .into_iter()
            .find(|p| p["handoffId"] == "h-2")
    })
    .await;
    assert_eq!(answer["ok"], true);
    assert_eq!(inputs(&h.host).len(), 1);
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn app_events_require_sender_authorization_and_skip_link_code_dms() {
    let (h, app_events) = harness_with_app_events().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();

    super::flow::handle_inbound(
        &h.host,
        &rt,
        DEFAULT_CONNECTION_ID,
        &mention("EvAppDenied", "1700000400.000001", "U0DENIED", lease),
    )
    .await
    .unwrap();
    assert!(app_events.snapshot().is_empty());

    let code = slack(
        handle_command(
            &h.host,
            SlackChannelOp::IssueLinkCode {
                connection_id: DEFAULT_CONNECTION_ID.into(),
            },
        )
        .await
        .unwrap(),
    )
    .link_code
    .unwrap();
    let mut link = mention("EvAppLink", "1700000400.000002", "U0LINK", lease);
    link["isDirectMessage"] = json!(true);
    link["surface"] = json!("dm");
    link["text"] = json!(format!("link {}", code.code));
    link["dedup"]["channelId"] = json!("D0DM");
    link["dedup"]["conversationKey"] = json!("T0123:D0DM:1700000400.000002");
    let mut app_event_link = link.clone();
    app_event_link["appEventKind"] = json!("message");
    super::flow::handle_inbound(&h.host, &rt, DEFAULT_CONNECTION_ID, &app_event_link)
        .await
        .unwrap();
    assert!(
        rt.manager()
            .auth()
            .lookup_linked_account(DEFAULT_CONNECTION_ID, "T0123", "U0LINK")
            .unwrap()
            .is_none(),
        "read-only app-event authorization does not redeem the code"
    );
    super::flow::handle_inbound(&h.host, &rt, DEFAULT_CONNECTION_ID, &link)
        .await
        .unwrap();
    assert_eq!(
        rt.manager()
            .auth()
            .lookup_linked_account(DEFAULT_CONNECTION_ID, "T0123", "U0LINK")
            .unwrap()
            .as_deref(),
        Some("owner")
    );
    assert!(app_events.snapshot().is_empty());

    for envelope in [
        app_event_only("EvOnlyDenied", "1700000400.000003", "U0DENIED", lease),
        reaction("EvReactionDenied", "1700000400.000004", "U0DENIED", lease),
    ] {
        super::flow::handle_inbound(&h.host, &rt, DEFAULT_CONNECTION_ID, &envelope)
            .await
            .unwrap();
    }
    assert!(app_events.snapshot().is_empty());

    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0ALLOWED", "owner", 1)
        .unwrap();
    let only = app_event_only("EvOnlyAllowed", "1700000400.000005", "U0ALLOWED", lease);
    super::flow::handle_inbound(&h.host, &rt, DEFAULT_CONNECTION_ID, &only)
        .await
        .unwrap();
    assert!(
        rt.conversations()
            .by_key(DEFAULT_CONNECTION_ID, "T0123:C0123456789:1700000400.000005")
            .unwrap()
            .is_none(),
        "an app-event-only message creates no chat conversation"
    );
    super::flow::handle_inbound(
        &h.host,
        &rt,
        DEFAULT_CONNECTION_ID,
        &reaction("EvReactionAllowed", "1700000400.000006", "U0ALLOWED", lease),
    )
    .await
    .unwrap();

    let events = app_events.snapshot();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].event_type, "message");
    assert_eq!(events[0].sender_id.as_deref(), Some("U0ALLOWED"));
    assert_eq!(
        events[0].dedup_key,
        "slack:T0123:C0123456789:1700000400.000005"
    );
    assert_eq!(events[1].event_type, "reaction_added");
    assert_eq!(events[1].text, ":thumbsup:");
    assert_eq!(
        events[1].dedup_key,
        "slack:T0123:reaction:C0123456789:1700000400.000006:U0ALLOWED:thumbsup"
    );
    assert_eq!(
        events[1].payload,
        json!({"reaction":"thumbsup","itemChannel":"C0123456789","itemTs":"1700000400.000006","user":"U0ALLOWED"})
    );
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retryable_app_event_sink_skips_chat_dedup_commit_and_redelivery_offers_again() {
    let (h, app_events) = harness_with_app_events().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0RETRY", "owner", 1)
        .unwrap();
    app_events.fail.store(true, Ordering::SeqCst);
    let envelope = mention("EvAppRetry", "1700000401.000001", "U0RETRY", lease);

    let error = super::flow::handle_inbound(&h.host, &rt, DEFAULT_CONNECTION_ID, &envelope)
        .await
        .unwrap_err();
    assert!(error.contains("retry"), "{error}");
    assert_eq!(app_events.attempts.load(Ordering::SeqCst), 1);
    assert!(app_events.snapshot().is_empty());
    assert_eq!(
        rt.manager().dedup().active_count(super::now_ms()).unwrap(),
        0
    );

    let conversation = rt
        .conversations()
        .by_key(DEFAULT_CONNECTION_ID, "T0123:C0123456789:1700000401.000001")
        .unwrap()
        .expect("chat delivery happened before the sink failed");
    let thread = goat2_contracts::ThreadId::new(conversation.thread_id);
    let input_count = || {
        h.host
            .store()
            .read_after(&thread, 0)
            .unwrap()
            .into_iter()
            .filter(|line| matches!(line.event, LogEvent::InputAccepted(_)))
            .count()
    };
    assert_eq!(input_count(), 1);

    app_events.fail.store(false, Ordering::SeqCst);
    super::flow::handle_inbound(&h.host, &rt, DEFAULT_CONNECTION_ID, &envelope)
        .await
        .unwrap();
    assert_eq!(app_events.attempts.load(Ordering::SeqCst), 2);
    assert_eq!(input_count(), 1, "chat input remains idempotent");
    assert!(rt.manager().dedup().active_count(super::now_ms()).unwrap() > 0);
    let events = app_events.snapshot();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event_type, "app_mention");
    assert_eq!(events[0].sender_id.as_deref(), Some("U0RETRY"));
    assert_eq!(
        events[0].conversation_key.as_deref(),
        Some("T0123:C0123456789:1700000401.000001")
    );
    assert_eq!(
        events[0].dedup_key,
        "slack:T0123:C0123456789:1700000401.000001"
    );
    assert_eq!(events[0].payload["text"], "deploy staging");
    assert!(events[0].ingress_signature_verified);
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_notifications_are_posted_once_and_an_unknown_outcome_is_never_resent() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease_seq = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0ALICE", "owner", 1)
        .unwrap();
    h.emit(SlackBridgeEvent::Inbound {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        handoff_id: "h-1".into(),
        envelope: mention("EvOut1", "1700000300.000100", "U0ALICE", lease_seq),
    });
    wait_for(|| {
        h.calls("slack/inbound_result")
            .into_iter()
            .find(|p| p["handoffId"] == "h-1")
    })
    .await;
    let conversation = rt
        .conversations()
        .by_key(DEFAULT_CONNECTION_ID, "T0123:C0123456789:1700000300.000100")
        .unwrap()
        .unwrap();
    let thread = goat2_contracts::ThreadId::new(conversation.thread_id.clone());

    // The first post times out after the helper took it: ambiguous.
    *h.helper.answer.lock().unwrap() = Box::new(|method, params| {
        if method == "slack/post" {
            return Err(SlackTransportError::Timeout(Duration::from_secs(60)));
        }
        default_answer(method, params)
    });
    h.host
        .append(
            &thread,
            vec![LogEvent::UserNotified(UserNotified {
                work: None,
                stall: None,
                webhook: None,
                run_id: None,
                kind: NotifyKind::Result,
                text: "Staging is deployed.".into(),
                source: None,
            })],
        )
        .unwrap();
    scan_thread(&h.host, &rt, thread.as_str()).await;
    flush_once(&rt, DEFAULT_CONNECTION_ID, lease_seq).await;
    // The bridge's own flush loop may be the one that sent it: wait for the row to settle.
    let row_of = |text: &str| {
        rt.manager()
            .outbox()
            .list_by_connection(DEFAULT_CONNECTION_ID)
            .unwrap()
            .into_iter()
            .find(|r| r.text == text)
    };
    let reply = wait_for(|| {
        row_of("Staging is deployed.").filter(|r| r.status != SlackOutboxStatus::InFlight)
    })
    .await;
    assert_eq!(reply.status, SlackOutboxStatus::Ambiguous);
    assert_eq!(
        reply.reply_address.thread_ts.as_deref(),
        Some("1700000300.000100")
    );

    // Later flushes never post it again, and a rescan queues nothing new.
    *h.helper.answer.lock().unwrap() = Box::new(default_answer);
    scan_thread(&h.host, &rt, thread.as_str()).await;
    flush_once(&rt, DEFAULT_CONNECTION_ID, lease_seq).await;
    let posts = h.calls("slack/post");
    assert_eq!(
        posts
            .iter()
            .filter(|p| p["text"] == "Staging is deployed.")
            .count(),
        1,
        "the ambiguous reply was attempted exactly once"
    );
    // The connection's error is recorded just after the row settles, maybe by the flush loop.
    let error = wait_for(|| {
        rt.manager()
            .get_connection(DEFAULT_CONNECTION_ID, super::now_ms())
            .unwrap()
            .unwrap()
            .last_delivery_error
    })
    .await;
    assert_eq!(error.code, "ambiguous");

    // A later notification goes out normally.
    h.host
        .append(
            &thread,
            vec![LogEvent::UserNotified(UserNotified {
                work: None,
                stall: None,
                webhook: None,
                run_id: None,
                kind: NotifyKind::Result,
                text: "Done.".into(),
                source: None,
            })],
        )
        .unwrap();
    scan_thread(&h.host, &rt, thread.as_str()).await;
    flush_once(&rt, DEFAULT_CONNECTION_ID, lease_seq).await;
    let delivered =
        wait_for(|| row_of("Done.").filter(|r| r.status != SlackOutboxStatus::InFlight)).await;
    assert_eq!(delivered.status, SlackOutboxStatus::Delivered);
    h.host.shutdown().await;
}

#[test]
fn delivery_of_maps_helper_failures_to_outbox_outcomes() {
    use super::delivery_of;
    use goat2_host_channels::slack::SlackDeliveryResult as D;
    assert!(matches!(
        delivery_of(Err(SlackTransportError::Timeout(Duration::from_secs(1)))),
        D::Ambiguous { .. }
    ));
    assert!(matches!(
        delivery_of(Err(SlackTransportError::Lost("exited".into()))),
        D::Ambiguous { .. }
    ));
    assert!(matches!(
        delivery_of(Err(SlackTransportError::NotSent("no helper".into()))),
        D::RetryableError { .. }
    ));
    assert!(matches!(
        delivery_of(Ok(json!({"outcome": "ambiguous", "message": "drop"}))),
        D::Ambiguous { .. }
    ));
    assert!(matches!(
        delivery_of(Ok(
            json!({"outcome": "retryable", "message": "429", "retryAfterMs": 3000})
        )),
        D::RetryableError {
            retry_after_ms: Some(3000),
            ..
        }
    ));
    assert!(matches!(
        delivery_of(Ok(
            json!({"outcome": "permanent", "code": "not_in_channel", "message": "x"})
        )),
        D::PermanentError { .. }
    ));
    assert!(matches!(
        delivery_of(Ok(json!({"outcome": "delivered", "ts": "1.2"}))),
        D::Delivered { .. }
    ));
}

#[test]
fn a_direct_message_is_one_conversation_per_dm_channel_even_in_a_thread() {
    use goat2_host_channels::slack::SlackInboundEvent;
    let event = |thread_ts: Option<&str>, dm: bool| SlackInboundEvent {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        holder_machine_id: "h".into(),
        lease_seq: 1,
        event_id: None,
        client_msg_id: None,
        team_id: "T0123".into(),
        team_name: None,
        channel_id: "D0123456789".into(),
        channel_name: None,
        is_direct_message: dm,
        user_id: "U0ALICE".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: thread_ts.map(str::to_owned),
        message_ts: "1700000900.000200".into(),
        reply_broadcast: false,
        text: "hi".into(),
        requested_runtime_mode: None,
    };
    let (top, top_address) = super::flow::conversation_of(&event(None, true));
    let (threaded, threaded_address) =
        super::flow::conversation_of(&event(Some("1700000900.000100"), true));
    assert_eq!(top, "T0123:D0123456789:dm");
    assert_eq!(threaded, top);
    assert_eq!(top_address.thread_ts, None);
    assert_eq!(threaded_address.thread_ts, None);
    let (channel, address) = super::flow::conversation_of(&event(None, false));
    assert_eq!(channel, "T0123:D0123456789:1700000900.000200");
    assert_eq!(address.thread_ts.as_deref(), Some("1700000900.000200"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_lease_ends_the_old_bridge_and_starts_again_under_a_new_lease() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    rt.set_restart_delay(Duration::from_millis(200));
    let first = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    h.emit(SlackBridgeEvent::Sidecar {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        event: json!({ "type": "lease_lost", "connectionId": DEFAULT_CONNECTION_ID, "leaseSeq": first, "reason": "expired" }),
    });
    // Allow 15 s on a loaded machine.
    let mut restarted = None;
    for _ in 0..1_500 {
        if h.calls("slack/start").len() == 2 {
            restarted = rt.running_lease(DEFAULT_CONNECTION_ID);
            if restarted.is_some() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let second = restarted.expect("bridge restarted");
    assert!(
        second > first,
        "a new lease ({second}) above the lost one ({first})"
    );
    assert!(
        !h.calls("slack/stop").is_empty(),
        "the old sidecar was stopped"
    );
    h.host.shutdown().await;
}

fn lease_lost_event(seq: u64) -> SlackBridgeEvent {
    SlackBridgeEvent::Sidecar {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        event: json!({ "type": "lease_lost", "connectionId": DEFAULT_CONNECTION_ID, "leaseSeq": seq, "reason": "expired" }),
    }
}

/// Once Host::shutdown returns, no Slack task is left and none holds the host (the store lock).
fn assert_released(h: &Harness, rt: &Arc<super::SlackRuntime>) {
    assert_eq!(
        Arc::strong_count(&h.host.inner),
        1,
        "a task still holds the host (and the store lock) after shutdown"
    );
    assert_eq!(Arc::strong_count(rt), 1, "a Slack task still runs");
}

/// Review R1 P1: a lost lease takes the bridge out and aborts its loops, then waits in its
/// slack/stop; shutdown aborts that task there. The bridge's loops (the lease loop holds the host)
/// are no longer registered, and are still joined before shutdown returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_while_a_lost_lease_stops_its_bridge_joins_the_bridge_loops() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    rt.set_restart_delay(Duration::from_secs(60));
    let first = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    *h.helper.stop_delay.lock().unwrap() = Duration::from_millis(500);
    let stops = h.calls("slack/stop").len();
    h.emit(lease_lost_event(first));
    wait_for(|| (h.calls("slack/stop").len() > stops).then_some(())).await;
    assert!(rt.running_lease(DEFAULT_CONNECTION_ID).is_none());
    h.host.shutdown().await;
    assert_released(&h, &rt);
}

/// Review R1 P1: the helper's exit ends every bridge (loops aborted, out of the registry) and
/// schedules a restart; shutdown after it joins those loops and the restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_after_the_helper_exited_joins_the_bridge_loops_it_ended() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    rt.set_restart_delay(Duration::from_secs(60));
    h.emit(SlackBridgeEvent::Exited {
        reason: "helper exited".into(),
    });
    wait_for(|| {
        rt.running_lease(DEFAULT_CONNECTION_ID)
            .is_none()
            .then_some(())
    })
    .await;
    h.host.shutdown().await;
    assert_released(&h, &rt);
}

/// Host::shutdown stops background waits, engines, checkpoints and bots before the Slack runtime.
/// A restart falling due in that window (here: at once) never starts a bridge, so a quitting host
/// takes no new lease.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_during_the_restart_delay_never_starts_the_bridge_again() {
    /// A background wait whose drop blocks until released: Host::shutdown, which aborts and
    /// joins background waits right after it fences bridge starts, stays there until then.
    struct HoldShutdown(
        Option<tokio::sync::oneshot::Sender<()>>,
        std::sync::mpsc::Receiver<()>,
    );
    impl Drop for HoldShutdown {
        fn drop(&mut self) {
            if let Some(held) = self.0.take() {
                let _ = held.send(());
            }
            // Returns once released, or at once if the test ended (its sender dropped).
            let _ = self.1.recv();
        }
    }
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    rt.set_restart_delay(Duration::ZERO);
    let first = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    let (held_tx, held) = tokio::sync::oneshot::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let hold = HoldShutdown(Some(held_tx), release_rx);
    h.host.spawn_background_wait(async move {
        let _hold = hold;
        std::future::pending::<()>().await;
    });
    let host = h.host.clone();
    let shutdown = tokio::spawn(async move { host.shutdown().await });
    tokio::time::timeout(Duration::from_secs(30), held)
        .await
        .expect("host shutdown reaches its background waits")
        .unwrap();
    // Shutdown is held: the lease is lost, the bridge goes down and its restart is due at once.
    // The fence leaves that restart pending, so seeing it pending proves the loss was handled.
    h.emit(lease_lost_event(first));
    wait_for(|| {
        rt.restarting
            .lock()
            .unwrap()
            .contains(DEFAULT_CONNECTION_ID)
            .then_some(())
    })
    .await;
    assert!(rt.running_lease(DEFAULT_CONNECTION_ID).is_none());
    release.send(()).unwrap();
    shutdown.await.unwrap();
    assert_eq!(h.calls("slack/start").len(), 1, "no start after shutdown");
    assert!(rt.running_lease(DEFAULT_CONNECTION_ID).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_and_stale_lease_loss_notices_restart_once_and_never_stop_the_new_bridge() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    rt.set_restart_delay(Duration::from_millis(300));
    let first = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    h.emit(lease_lost_event(first + 50)); // about a lease this bridge never had
    h.emit(lease_lost_event(first));
    h.emit(lease_lost_event(first));
    let second = wait_for(|| {
        rt.running_lease(DEFAULT_CONNECTION_ID)
            .filter(|seq| *seq != first)
    })
    .await;
    let methods: Vec<String> = h
        .helper
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|(m, p)| format!("{m} {}", p.get("leaseSeq").cloned().unwrap_or_default()))
        .collect();
    assert_eq!(
        h.calls("slack/start").len(),
        2,
        "exactly one restart: {methods:?}"
    );

    // A late notice about the old lease, and a manual reconnect racing nothing: the new bridge stays.
    h.emit(lease_lost_event(first));
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(rt.running_lease(DEFAULT_CONNECTION_ID), Some(second));
    assert_eq!(h.calls("slack/start").len(), 2);
    h.host.shutdown().await;
}

fn reconnect_op() -> SlackChannelOp {
    SlackChannelOp::Reconnect {
        connection_id: DEFAULT_CONNECTION_ID.into(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_racing_a_command_start_leaves_no_bridge_and_no_activity() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    *h.helper.start_delay.lock().unwrap() = Duration::from_millis(400);
    let host = h.host.clone();
    let reconnect = tokio::spawn(async move { handle_command(&host, reconnect_op()).await });
    // The reconnect is inside its helper start (between its closing check and registration).
    wait_for(|| (h.calls("slack/start").len() == 2).then_some(())).await;
    h.host.shutdown().await;
    let _ = reconnect.await.unwrap();
    assert!(
        rt.running_lease(DEFAULT_CONNECTION_ID).is_none(),
        "no bridge survives shutdown"
    );
    let after = h.helper.calls.lock().unwrap().len();
    let last = h
        .helper
        .calls
        .lock()
        .unwrap()
        .last()
        .map(|(m, _)| m.clone());
    assert_eq!(
        last.as_deref(),
        Some("slack/stop"),
        "the sidecar it started was stopped"
    );
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    assert_eq!(
        h.helper.calls.lock().unwrap().len(),
        after,
        "no helper request after shutdown"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_loss_notice_never_stops_the_bridge_a_reconnect_started() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    rt.set_restart_delay(Duration::from_millis(100));
    let first = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    *h.helper.start_delay.lock().unwrap() = Duration::from_millis(400);
    let host = h.host.clone();
    let reconnect = tokio::spawn(async move { handle_command(&host, reconnect_op()).await });
    wait_for(|| (h.calls("slack/start").len() == 2).then_some(())).await;
    // The old lease's loss arrives while the reconnect is registering its new bridge.
    h.emit(lease_lost_event(first));
    reconnect.await.unwrap().unwrap();
    let second = rt
        .running_lease(DEFAULT_CONNECTION_ID)
        .expect("reconnected");
    assert_ne!(second, first);
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    assert_eq!(
        rt.running_lease(DEFAULT_CONNECTION_ID),
        Some(second),
        "the new bridge stays"
    );
    assert_eq!(
        h.calls("slack/start").len(),
        2,
        "no restart for the old lease"
    );
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnecting_during_the_restart_delay_keeps_slack_off() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    rt.set_restart_delay(Duration::from_millis(500));
    let first = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    h.emit(lease_lost_event(first));
    wait_for(|| {
        rt.running_lease(DEFAULT_CONNECTION_ID)
            .is_none()
            .then_some(())
    })
    .await;
    handle_command(
        &h.host,
        SlackChannelOp::Disconnect {
            connection_id: DEFAULT_CONNECTION_ID.into(),
        },
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    assert!(rt.running_lease(DEFAULT_CONNECTION_ID).is_none());
    assert_eq!(
        h.calls("slack/start").len(),
        1,
        "a disconnected connection is not restarted"
    );
    h.host.shutdown().await;
}

#[tokio::test]
async fn legacy_slack_channel_commands_work_with_multiple_workspaces() {
    let h = harness().await;
    let rt = runtime(&h.host).unwrap();
    let mgr = rt.manager();
    // Seed two OAuth-style multi-workspace Slack rows (neither is slack-default).
    mgr.upsert_oauth_connection("slack-T_ZETA", "T_ZETA", Some("U_Z"), None, 1_000)
        .unwrap();
    mgr.upsert_oauth_connection("slack-T_ALPHA", "T_ALPHA", Some("U_A"), None, 1_000)
        .unwrap();
    // Legacy GetSettings (no connection_id) resolves deterministically to lexicographically first ("slack-T_ALPHA").
    let first = handle_command(&h.host, SlackChannelOp::GetSettings)
        .await
        .unwrap();
    let first_cfg = first.slack_channel.unwrap().config.unwrap();
    assert_eq!(first_cfg.connection_id, "slack-T_ALPHA");
    assert_eq!(first_cfg.team_id.as_deref(), Some("T_ALPHA"));

    // Legacy IssueLinkCode targeting the second workspace by explicit connection_id still works.
    let second = handle_command(
        &h.host,
        SlackChannelOp::IssueLinkCode {
            connection_id: "slack-T_ZETA".into(),
        },
    )
    .await
    .unwrap();
    let second_res = second.slack_channel.unwrap();
    assert_eq!(
        second_res.config.as_ref().map(|c| c.connection_id.as_str()),
        Some("slack-T_ZETA")
    );
    assert!(second_res.link_code.is_some());

    // Unified BotChannelOp::ListConnections sees both Slack workspaces.
    let unified = h
        .host
        .command(goat2_contracts::ClientFrame::BotChannel {
            req_id: "r-list".into(),
            client_request_id: "cid-list-multi".into(),
            request: goat2_contracts::BotChannelOp::ListConnections {
                platform: Some(goat2_contracts::ChannelPlatform::Slack),
            },
            machine: None,
        })
        .await
        .unwrap();
    let Some(goat2_contracts::BotChannelResult::Connections { connections }) =
        unified.bot_channel.as_deref()
    else {
        panic!("expected Connections result");
    };
    assert_eq!(connections.len(), 2);
    assert!(
        connections
            .iter()
            .any(|c| c.connection_id == "slack-T_ALPHA")
    );
    assert!(
        connections
            .iter()
            .any(|c| c.connection_id == "slack-T_ZETA")
    );
    h.host.shutdown().await;
}

/// Moved from `goat2-host-core/src/core/commands/dedupe_tests.rs` (P16-1 C1.5):
/// with `SlackDispatch` installed, unified bot channels open at host start, list connections,
/// and bypass the in-memory command dedupe cache.
#[tokio::test]
async fn bot_channel_default_enabled_lists_connections_and_bypasses_dedupe() {
    use crate::api::WsHost;
    use goat2_contracts::{BotChannelOp, BotChannelResult, ClientFrame};

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into())
            .with_slack_runtime(Arc::new(crate::SlackDispatch)),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    assert!(host.bot_channels_enabled());
    assert!(host.serves_bot_channels());
    let reply = host
        .command(ClientFrame::BotChannel {
            req_id: "r-bot-ok".into(),
            client_request_id: "cid-bot-list-1".into(),
            request: BotChannelOp::ListConnections { platform: None },
            machine: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        reply.bot_channel.as_deref(),
        Some(BotChannelResult::Connections { connections }) if connections.is_empty()
    ));
    assert!(!host.has_dedupe_entry_for_test("cid-bot-list-1"));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_tool_saves_are_write_only_and_never_restart_the_bridge() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    rt.manager
        .upsert_oauth_connection("managed", "T2", None, None, super::now_ms())
        .unwrap();
    let before = h.helper.calls.lock().unwrap().len();
    for (cid, team) in [(DEFAULT_CONNECTION_ID, "T0123"), ("managed", "T2")] {
        let search = |team: &str, token: Option<&str>| SlackChannelOp::SetSearchToken {
            connection_id: cid.into(),
            team_id: team.into(),
            user_token: token.map(Into::into),
        };
        let permissions = |team: &str| SlackChannelOp::SetToolOptIns {
            connection_id: Some(cid.into()),
            team_id: Some(team.into()),
            expected_tool_opt_ins: Some(Default::default()),
            tool_opt_ins: goat2_contracts::SlackToolOptIns {
                search: true,
                ..Default::default()
            },
        };
        let token = concat!("xox", "p-123456789-123456789-WriteOnlyMarker");
        for op in [
            permissions("T_WRONG"),
            SlackChannelOp::SetToolOptIns {
                connection_id: None,
                team_id: Some(team.into()),
                expected_tool_opt_ins: Some(Default::default()),
                tool_opt_ins: Default::default(),
            },
            search("T_WRONG", Some(token)),
            search(team, Some(BOT_TOKEN)),
            search(team, Some("")),
        ] {
            let err = handle_command(&h.host, op).await.unwrap_err();
            assert_eq!(err.reason, Reason::InvalidRequest.as_str());
            assert!(!err.message.contains(token) && !err.message.contains(BOT_TOKEN));
        }
        assert!(rt.manager.user_token(cid).unwrap().is_none());
        assert!(!rt.manager.tool_opt_ins(cid).search);
        handle_command(&h.host, permissions(team)).await.unwrap();
        let op = search(team, Some(token));
        assert!(!format!("{op:?}").contains(token));
        let saved = slack(handle_command(&h.host, op).await.unwrap());
        assert!(!serde_json::to_string(&saved).unwrap().contains(token));
        let config = saved.config.unwrap();
        assert_eq!(config.connection_id, cid);
        assert!(config.has_user_token && config.tool_opt_ins.search);
        assert!(
            handle_command(&h.host, search("T_WRONG", None))
                .await
                .is_err()
        );
        assert!(rt.manager.user_token(cid).unwrap().as_deref() == Some(token));
        let cleared = slack(handle_command(&h.host, search(team, None)).await.unwrap());
        let config = cleared.config.unwrap();
        assert!(!config.has_user_token && config.tool_opt_ins.search);
        assert!(rt.manager.user_token(cid).unwrap().is_none());
    }
    assert_eq!(h.helper.calls.lock().unwrap().len(), before);
    h.host.shutdown().await;
}

/// Fleet Hub decision 2a: a message with attachments stores its app event before the ACK,
/// independent of the attachment delivery that follows it; a retryable failure is redelivered and
/// the redelivery does not fire twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_with_attachments_stores_its_app_event_before_the_ack() {
    let (h, app_events) = harness_with_app_events().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0FILES", "owner", 1)
        .unwrap();
    let mut envelope = mention("EvAppFiles", "1700000402.000001", "U0FILES", lease);
    envelope["attachments"] = json!([{
        "id": "F-APP-1",
        "filename": "report.png",
        "mimeType": "image/png",
        "sizeBytes": 128,
        "downloadUrl": "https://files.slack.com/files-pri/T0123-F1/report.png"
    }]);

    app_events.fail.store(true, Ordering::SeqCst);
    let error = super::flow::handle_inbound(&h.host, &rt, DEFAULT_CONNECTION_ID, &envelope)
        .await
        .unwrap_err();
    assert!(error.contains("retry"), "{error}");
    assert_eq!(app_events.attempts.load(Ordering::SeqCst), 1);
    assert_eq!(
        rt.manager().dedup().active_count(super::now_ms()).unwrap(),
        0,
        "no chat deduplication before the app event is stored"
    );

    app_events.fail.store(false, Ordering::SeqCst);
    super::flow::handle_inbound(&h.host, &rt, DEFAULT_CONNECTION_ID, &envelope)
        .await
        .unwrap();
    assert!(rt.manager().dedup().active_count(super::now_ms()).unwrap() > 0);
    let events = app_events.snapshot();
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].dedup_key,
        "slack:T0123:C0123456789:1700000402.000001"
    );

    // A Slack retry of the same event is a chat duplicate and offers nothing more.
    super::flow::handle_inbound(&h.host, &rt, DEFAULT_CONNECTION_ID, &envelope)
        .await
        .unwrap();
    assert_eq!(app_events.attempts.load(Ordering::SeqCst), 2);
    assert_eq!(app_events.snapshot().len(), 1);
    h.host.shutdown().await;
}
