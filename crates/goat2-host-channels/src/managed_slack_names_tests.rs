//! Names in the notes of one-click Slack: real inbound frames without names (what the bridge sends),
//! a local Slack Web API, and the lookup that runs beside the message.

use axum::{Router, http::Uri, response::IntoResponse};
use serde_json::json;

use super::super::managed_slack;
use super::*;
use crate::provenance::{ReadTools, ReplyDelivery, live_provenance, render_external_message_note};

const ROOM: &str = "C000ALPHA";
const USER: &str = "U000ALICE";
const HOUR_MS: u64 = 60 * 60 * 1000;

type Answers = Arc<Mutex<Box<dyn Fn(&str, &str) -> (u16, Value) + Send>>>;

/// Slack's answers to (method, room or user), and the lookups it got with their bot token.
struct Slack {
    base: String,
    answers: Answers,
    asked: Arc<Mutex<Vec<(String, String, String)>>>,
    /// Holds every answer back while the test keeps it locked.
    gate: Arc<tokio::sync::RwLock<()>>,
}

impl Slack {
    async fn start(answers: impl Fn(&str, &str) -> (u16, Value) + Send + 'static) -> Self {
        let answers: Answers = Arc::new(Mutex::new(Box::new(answers)));
        let asked = Arc::<Mutex<Vec<_>>>::default();
        let gate = Arc::<tokio::sync::RwLock<()>>::default();
        let state = (answers.clone(), asked.clone(), gate.clone());
        let handler = move |uri: Uri, headers: axum::http::HeaderMap| {
            let (answers, asked, gate) = state.clone();
            async move {
                let method = uri.path().trim_start_matches('/').to_owned();
                let query = uri.query().unwrap_or_default();
                let id = query
                    .split('&')
                    .find_map(|pair| {
                        pair.strip_prefix("channel=")
                            .or_else(|| pair.strip_prefix("user="))
                    })
                    .unwrap_or_default()
                    .to_owned();
                if !matches!(method.as_str(), "conversations.info" | "users.info") {
                    return axum::Json(json!({"ok": true, "ts": "1700000900.000001"}))
                        .into_response();
                }
                let token = headers["authorization"].to_str().unwrap().to_owned();
                asked
                    .lock()
                    .unwrap()
                    .push((method.clone(), id.clone(), token));
                let _open = gate.read().await;
                let (status, body) = (answers.lock().unwrap())(&method, &id);
                (
                    axum::http::StatusCode::from_u16(status).unwrap(),
                    [("retry-after", "0")],
                    axum::Json(body),
                )
                    .into_response()
            }
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(handler);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            base,
            answers,
            asked,
            gate,
        }
    }

    fn answer(&self, answers: impl Fn(&str, &str) -> (u16, Value) + Send + 'static) {
        *self.answers.lock().unwrap() = Box::new(answers);
    }

    fn asked(&self, method: &str) -> usize {
        let asked = self.asked.lock().unwrap();
        asked.iter().filter(|(called, ..)| called == method).count()
    }
}

fn named(name: &'static str) -> impl Fn(&str, &str) -> (u16, Value) + Send + 'static {
    move |method, id| {
        let body = match method {
            "users.info" => json!({"ok": true, "user": {"id": id, "name": "alice",
                "profile": {"display_name": "Alice Kim"}}}),
            _ => json!({"ok": true, "channel": {"id": id, "name": name, "is_private": true}}),
        };
        (200, body)
    }
}

fn refused(error: &'static str) -> impl Fn(&str, &str) -> (u16, Value) + Send + 'static {
    move |_, _| (200, json!({"ok": false, "error": error}))
}

/// The host: keeps where each delivered message says it came from.
#[derive(Default)]
struct Inbox(Mutex<Vec<InputSource>>);

#[async_trait]
impl UnifiedChannelInboundSink for Inbox {
    async fn deliver_inbound(
        &self,
        msg: UnifiedInboundMessage,
        _: OnAccepted<'_>,
    ) -> Result<ThreadId, String> {
        self.0.lock().unwrap().push(msg.input_source);
        Ok(ThreadId::new(msg.suggested_thread_id))
    }
}

struct Rig {
    mgr: UnifiedBotChannelsManager,
    inbox: Arc<Inbox>,
    sent: u32,
}

impl Rig {
    fn new(mgr: UnifiedBotChannelsManager) -> Self {
        let inbox = Arc::default();
        Self {
            mgr,
            inbox,
            sent: 0,
        }
    }

    fn deps(&self) -> &RuntimeDeps {
        &self.mgr.supervisor().deps
    }

    /// One message as the bridge forwards it, without any name. Returns the note of that message.
    async fn message_in(&mut self, connection: &str, team: &str, room: &str) -> String {
        self.sent += 1;
        let ts = format!("17000001{:02}.000100", self.sent);
        let frame = json!({"platform": "slack", "kind": "message", "eventType": "app_mention",
            "channelType": "channel", "externalScopeId": team, "connectionId": connection,
            "channelId": room, "messageId": ts, "senderId": USER,
            "text": "<@U00000BOT> fix the build", "dedupKey": format!("slack:event:{ts}")});
        let sink: Arc<dyn UnifiedChannelInboundSink> = self.inbox.clone();
        process_managed_slack_frame(self.deps(), &sink, &frame)
            .await
            .unwrap();
        let source = self.inbox.0.lock().unwrap().last().unwrap().clone();
        let prov = live_provenance(
            &source,
            &[self.mgr.slack()],
            ReadTools::NotChecked,
            ReplyDelivery::Automatic,
        );
        render_external_message_note(&prov.unwrap())
    }

    async fn message(&mut self) -> String {
        self.message_in(A, TEAM_A, ROOM).await
    }

    async fn lookups_end(&self) {
        let mut lookups = std::mem::take(&mut *self.deps().slack_name_lookups.lock().unwrap());
        while let Some(ended) = lookups.join_next().await {
            ended.unwrap();
        }
    }
}

#[tokio::test]
async fn a_first_message_never_waits_for_a_name_and_the_next_one_shows_it() {
    let dir = tempfile::tempdir().unwrap();
    let slack = Slack::start(named("release-room")).await;
    let mut rig = Rig::new(manager(dir.path()).with_slack_api_base(slack.base.clone()));

    let stalled = slack.gate.clone().write_owned().await;
    let first = tokio::time::timeout(Duration::from_secs(5), rig.message())
        .await
        .expect("the message waited for the lookup");
    assert!(
        first.contains(ROOM) && !first.contains("release-room"),
        "{first}"
    );
    // More messages while Slack is slow share the one lookup.
    rig.message().await;
    rig.message().await;
    drop(stalled);
    rig.lookups_end().await;
    assert_eq!(slack.asked("conversations.info"), 1);

    let next = rig.message().await;
    assert!(
        next.contains(ROOM) && next.contains("release-room"),
        "{next}"
    );
    // The member lookup is off: the sender's profile is not read.
    assert!(next.contains(USER) && !next.contains("Alice Kim"), "{next}");
    rig.lookups_end().await;
    assert_eq!(
        (slack.asked("conversations.info"), slack.asked("users.info")),
        (1, 0)
    );
    rig.mgr.shutdown().await;
}

#[tokio::test]
async fn a_restarted_host_still_knows_the_room() {
    let dir = tempfile::tempdir().unwrap();
    let slack = Slack::start(named("release-room")).await;
    let mut rig = Rig::new(manager(dir.path()).with_slack_api_base(slack.base.clone()));
    rig.message().await;
    rig.lookups_end().await;
    rig.mgr.shutdown().await;
    drop(rig);

    let mut rig = Rig::new(unused_manager(dir.path()).with_slack_api_base(slack.base.clone()));
    rig.sent = 1;
    let note = rig.message().await;
    assert!(note.contains("release-room"), "{note}");
    rig.lookups_end().await;
    assert_eq!(slack.asked("conversations.info"), 1);
    rig.mgr.shutdown().await;
}

#[tokio::test]
async fn a_renamed_room_shows_its_new_name_after_a_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let slack = Slack::start(named("old-name")).await;
    let mut rig = Rig::new(manager(dir.path()).with_slack_api_base(slack.base.clone()));
    rig.message().await;
    rig.lookups_end().await;
    slack.answer(named("new-name"));

    let fresh = rig.message().await;
    rig.lookups_end().await;
    assert!(fresh.contains("old-name"), "{fresh}");
    assert_eq!(slack.asked("conversations.info"), 1);

    rig.mgr.slack().age_names(HOUR_MS);
    rig.message().await;
    rig.lookups_end().await;
    let renamed = rig.message().await;
    assert!(
        renamed.contains("new-name") && !renamed.contains("old-name"),
        "{renamed}"
    );
    rig.mgr.shutdown().await;
}

#[tokio::test]
async fn a_missing_scope_leaves_the_id_and_is_not_asked_again_for_an_hour() {
    let dir = tempfile::tempdir().unwrap();
    let slack = Slack::start(refused("missing_scope")).await;
    let mut rig = Rig::new(manager(dir.path()).with_slack_api_base(slack.base.clone()));
    for _ in 0..3 {
        let note = rig.message().await;
        assert!(note.contains(ROOM), "{note}");
        rig.lookups_end().await;
    }
    assert_eq!(slack.asked("conversations.info"), 1);
    // The owner adds the scope: the name comes without a restart.
    slack.answer(named("release-room"));
    rig.mgr.slack().age_names(HOUR_MS);
    rig.message().await;
    rig.lookups_end().await;
    let note = rig.message().await;
    assert!(note.contains("release-room"), "{note}");
    rig.mgr.shutdown().await;
}

#[tokio::test]
async fn a_rate_limit_stops_the_lookups_of_every_room_of_that_connection() {
    let dir = tempfile::tempdir().unwrap();
    let slack = Slack::start(|_, _| (429, json!({"ok": false, "error": "ratelimited"}))).await;
    let mut rig = Rig::new(manager(dir.path()).with_slack_api_base(slack.base.clone()));
    let note = rig.message().await;
    assert!(note.contains(ROOM), "{note}");
    rig.lookups_end().await;
    // The connection's limiter made its own retries, then the lookups pause.
    let asked = slack.asked("conversations.info");
    assert!(asked >= 1);
    rig.message_in(A, TEAM_A, "C0000OTHER").await;
    rig.lookups_end().await;
    assert_eq!(slack.asked("conversations.info"), asked);

    slack.answer(named("release-room"));
    rig.message_in(B, TEAM_B, ROOM).await;
    rig.lookups_end().await;
    assert_eq!(slack.asked("conversations.info"), asked + 1);
    rig.mgr.slack().age_names(2 * 60 * 1000);
    rig.message().await;
    rig.lookups_end().await;
    let note = rig.message().await;
    assert!(note.contains("release-room"), "{note}");
    rig.mgr.shutdown().await;
}

#[tokio::test]
async fn two_connections_never_share_a_name() {
    let dir = tempfile::tempdir().unwrap();
    let slack = Slack::start(named("alpha-only")).await;
    let mut rig = Rig::new(manager(dir.path()).with_slack_api_base(slack.base.clone()));
    rig.message().await;
    rig.lookups_end().await;

    slack.answer(refused("channel_not_found"));
    let other = rig.message_in(B, TEAM_B, ROOM).await;
    rig.lookups_end().await;
    let other_next = rig.message_in(B, TEAM_B, ROOM).await;
    assert!(!other.contains("alpha-only"), "{other}");
    assert!(!other_next.contains("alpha-only"), "{other_next}");
    assert!(rig.message().await.contains("alpha-only"));
    let tokens: Vec<_> = {
        let asked = slack.asked.lock().unwrap();
        asked.iter().map(|(_, _, token)| token.clone()).collect()
    };
    assert_eq!(
        tokens,
        [TEAM_A, TEAM_B].map(|team| format!("Bearer xoxb-test-{team}"))
    );
    rig.mgr.shutdown().await;
}

#[tokio::test]
async fn the_sender_is_named_only_while_the_member_lookup_is_on() {
    let dir = tempfile::tempdir().unwrap();
    let slack = Slack::start(named("release-room")).await;
    let mut rig = Rig::new(manager(dir.path()).with_slack_api_base(slack.base.clone()));
    let members = |members| goat2_contracts::SlackToolOptIns {
        members,
        ..Default::default()
    };
    let manager = rig.mgr.slack().clone();
    manager
        .save_tool_opt_ins(A, members(true), now_ms())
        .unwrap();
    rig.message().await;
    rig.lookups_end().await;
    let on = rig.message().await;
    assert!(on.contains("Alice Kim") && on.contains(USER), "{on}");

    manager
        .save_tool_opt_ins(A, members(false), now_ms())
        .unwrap();
    let off = rig.message().await;
    rig.lookups_end().await;
    assert!(!off.contains("Alice Kim") && off.contains(USER), "{off}");
    assert_eq!(slack.asked("users.info"), 1);
    rig.mgr.shutdown().await;
}

#[tokio::test]
async fn a_removed_connection_forgets_its_rooms_and_shutdown_ends_a_stalled_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let slack = Slack::start(named("release-room")).await;
    let mut rig = Rig::new(manager(dir.path()).with_slack_api_base(slack.base.clone()));
    rig.message().await;
    rig.lookups_end().await;
    let manager = rig.mgr.slack().clone();
    assert!(manager.cached_channel_name(A, ROOM).is_some());

    let stalled = slack.gate.clone().write_owned().await;
    rig.message_in(B, TEAM_B, ROOM).await;
    manager.remove_connection(A, "machine", now_ms()).unwrap();
    assert_eq!(manager.cached_channel_name(A, ROOM), None);
    tokio::time::timeout(Duration::from_secs(5), rig.mgr.shutdown())
        .await
        .expect("shutdown waited for the lookup");
    drop(stalled);
    let again = unused_manager(dir.path());
    assert_eq!(again.slack().cached_channel_name(A, ROOM), None);
    assert!(managed_slack::workspace(&again.supervisor().deps, A).is_none());
}

/// A slow store write holds the connections' lock while a lookup retries. On this one-worker
/// runtime a lookup that waited for the lock on the worker would stop everything else.
#[tokio::test]
async fn a_lookup_that_waits_for_a_store_holds_up_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let slack = Slack::start(|_, _| (429, json!({"ok": false, "error": "ratelimited"}))).await;
    let mut rig = Rig::new(manager(dir.path()).with_slack_api_base(slack.base.clone()));
    let stalled = slack.gate.clone().write_owned().await;
    rig.message().await;
    eventually(|| slack.asked("conversations.info") == 1).await;

    let (release, released) = std::sync::mpsc::channel::<()>();
    let (held_tx, held) = tokio::sync::oneshot::channel();
    let manager = rig.mgr.slack().clone();
    let writer = std::thread::spawn(move || {
        let _lock = manager.hold_connections();
        held_tx.send(()).unwrap();
        released.recv_timeout(Duration::from_secs(5)).is_ok()
    });
    held.await.unwrap();
    // Slack answers 429, and the retry checks the lease against the held lock.
    drop(stalled);
    let mut ticks = tokio::time::interval(Duration::from_millis(10));
    for _ in 0..50 {
        ticks.tick().await;
    }
    release.send(()).unwrap();
    assert!(writer.join().unwrap(), "the lookup stopped the worker");
    rig.lookups_end().await;
    rig.mgr.shutdown().await;
}

async fn eventually(mut done: impl FnMut() -> bool) {
    let wait = async {
        while !done() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), wait)
        .await
        .expect("in time");
}
