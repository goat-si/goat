//! Discord turns through the real runtime, once per connection mode, against one server that is Discord and the bridge.

use goat2_contracts::TurnItem;
use goat2_host_api::ThreadLive;
use tokio::sync::broadcast;

use super::live_progress::{RunSink, line};
use super::*;
use crate::discord::{DiscordCompleteOAuthRequest, DiscordRestClient};
use crate::live_progress::discord_fake::{APP, FakeDiscord, TOKEN};

const OWNER: &str = "U1";
const OTHER: &str = "U2";

struct Turn {
    mgr: UnifiedBotChannelsManager,
    run: Arc<RunSink>,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    fake: Arc<FakeDiscord>,
    calls: mpsc::UnboundedReceiver<String>,
    inbound: mpsc::UnboundedReceiver<UnifiedInboundMessage>,
    /// Frames of the personal bot's gateway.
    gateway: mpsc::UnboundedSender<Value>,
    one_click: bool,
    dir: tempfile::TempDir,
}

/// Discord's gateway: it says hello, waits for the bot, then passes on what the test sends.
fn gateway(frames: mpsc::UnboundedReceiver<Value>) -> Router {
    let frames = Arc::new(tokio::sync::Mutex::new(frames));
    let info = |headers: HeaderMap| async move {
        let host = headers["host"].to_str().unwrap().to_owned();
        Json(json!({"url": format!("ws://{host}")}))
    };
    let socket = move |ws: WebSocketUpgrade| {
        let frames = frames.clone();
        async move {
            ws.on_upgrade(|mut socket| async move {
                let hello = json!({"op": 10, "d": {"heartbeat_interval": 45_000}});
                let _ = socket.send(AxumMsg::Text(hello.to_string().into())).await;
                let _identify = socket.next().await;
                let mut frames = frames.lock().await;
                while let Some(frame) = frames.recv().await {
                    let _ = socket.send(AxumMsg::Text(frame.to_string().into())).await;
                    if frame["op"] == 7 {
                        break;
                    }
                }
            })
        }
    };
    Router::new()
        .route("/gateway/bot", get(info))
        .route("/", get(socket))
}

impl Turn {
    async fn new(one_click: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (fake, calls) = FakeDiscord::new();
        let (frames, frames_rx) = mpsc::unbounded_channel();
        let url = FakeDiscord::serve(gateway(frames_rx).merge(fake.router())).await;
        let api = DiscordRestClient::with_base_url(url.clone()).unwrap();
        let mgr = build_mgr(dir.path(), api, None, &url)
            .with_outbox_flush_interval(Duration::from_millis(25));
        if one_click {
            let request = DiscordCompleteOAuthRequest {
                connection_id: "dc".into(),
                guild_id: "G1".into(),
                now_ms: 1,
                ..Default::default()
            };
            mgr.discord().complete_oauth_managed(request).unwrap();
        } else {
            let request = crate::discord::DiscordConfigureByobRequest {
                connection_id: "dc".into(),
                enabled: true,
                bot_token: Some("bot-CANARY".into()),
                ..Default::default()
            };
            mgr.discord().configure_byob(request).await.unwrap();
        }
        for user in [OWNER, OTHER] {
            let now = crate::unified_manager::now_ms();
            let code = mgr
                .discord()
                .issue_link_code("dc", "owner", now)
                .unwrap()
                .code;
            mgr.discord()
                .redeem_link_code("dc", user, &code, None, now)
                .unwrap();
        }
        let creds = one_click.then(|| ("jwt".to_owned(), "node".to_owned()));
        let (inner, inbound) = MockSink::new(creds);
        let run = Arc::new(RunSink {
            inner,
            busy: AtomicBool::new(true),
            live: broadcast::channel(64).0,
            ceiling: Mutex::default(),
            muted: AtomicBool::new(false),
        });
        let sink: Arc<dyn UnifiedChannelInboundSink> = run.clone();
        mgr.start(sink.clone());
        Self {
            mgr,
            run,
            sink,
            fake,
            calls,
            inbound,
            gateway: frames,
            one_click,
            dir,
        }
    }

    /// A slash command, or a press when the text is a button's id, in a direct message.
    async fn interact(&self, user: &str, id: &str, text: &str) {
        if self.one_click {
            let frame = json!({"connectionId": "dc", "externalScopeId": format!("user:{user}"),
                "isDirectMessage": true, "channelId": "D1", "senderId": user, "text": text,
                "interactionId": id, "interactionToken": TOKEN, "applicationId": APP});
            let done = self.mgr.supervisor().test_discord_frame(&self.sink, frame);
            return done.await.unwrap();
        }
        let (kind, data) = match text.strip_prefix("/goat ") {
            Some(prompt) => {
                let option = json!({"type": 3, "name": "prompt", "value": prompt});
                (2, json!({"name": "goat", "options": [option]}))
            }
            None => (3, json!({"custom_id": text, "component_type": 2})),
        };
        self.gateway_event(
            "INTERACTION_CREATE",
            json!({"id": id, "application_id": APP, "token": TOKEN, "type": kind,
                "channel_id": "D1", "user": {"id": user, "username": user}, "data": data}),
        );
    }

    fn gateway_event(&self, name: &str, data: Value) {
        let frame = json!({"op": 0, "s": 2, "t": name, "d": data});
        self.gateway.send(frame).unwrap();
    }

    async fn thread(&mut self) -> ThreadId {
        let message = tokio::time::timeout(TEST_TIMEOUT, self.inbound.recv())
            .await
            .unwrap_or_else(|_| panic!("no inbound message, one_click: {}", self.one_click))
            .unwrap();
        ThreadId::new(message.suggested_thread_id)
    }

    /// The next call that a person can see, typing aside.
    async fn seen(&mut self) -> String {
        let next = async {
            loop {
                let call = self.calls.recv().await.unwrap();
                if !call.starts_with("typing") && !call.starts_with("ack") {
                    return call;
                }
            }
        };
        tokio::time::timeout(TEST_TIMEOUT * 2, next)
            .await
            .expect("a visible call")
    }

    fn answer(&self, thread: &ThreadId, text: &str) {
        self.run.busy.store(false, Ordering::SeqCst);
        let finish = json!({"type": "run.finished", "runId": "r", "outcome": "completed"});
        self.run.live.send(line(5, finish)).unwrap();
        let note = json!({"type": "user.notified", "runId": "r", "kind": "result", "text": text});
        self.run.live.send(line(6, note)).unwrap();
        self.run.inner.emit_bot_reply(thread, 6, text);
    }

    /// Ends every task of the connection and returns what it still wrote.
    async fn disconnect(&mut self) -> Vec<String> {
        self.mgr
            .supervisor()
            .stop_connection(ChannelPlatform::Discord, "dc")
            .await;
        std::iter::from_fn(|| self.calls.try_recv().ok())
            .filter(|call| !call.starts_with("typing") && !call.starts_with("ack"))
            .collect()
    }

    /// The row is written once the answer of the call is back.
    async fn recorded(&self) {
        let row = async {
            while self.left_behind() == 0 {
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(TEST_TIMEOUT, row)
            .await
            .expect("a row");
    }

    /// Progress messages a later start would clean up.
    fn left_behind(&self) -> i64 {
        let file = self.dir.path().join("channels/live_progress.sqlite");
        let db = rusqlite::Connection::open(file).unwrap();
        db.query_row("SELECT COUNT(*) FROM channel_live_messages", [], |row| {
            row.get(0)
        })
        .unwrap()
    }
}

/// F7 for slash commands: the answer takes over the reply, without the button, and nothing touches it afterwards.
#[tokio::test]
async fn a_slash_command_is_answered_in_its_own_reply_in_both_modes() {
    for one_click in [false, true] {
        let mut turn = Turn::new(one_click).await;
        if one_click {
            let frame = json!({"connectionId":"dc","guildId":"G1","senderId":OWNER,
                "authorIsBot":true,"channelId":"11","text":"/goat ignored","interactionId":"bot"});
            let bridge = turn.mgr.supervisor();
            bridge.test_discord_frame(&turn.sink, frame).await.unwrap();
            assert!(turn.inbound.try_recv().is_err());
        }
        turn.interact(OWNER, "i-1", "/goat fix the build").await;
        let thread = turn.thread().await;
        assert_eq!(turn.seen().await, "reply: Working… [Stop]");
        let search = json!({"id": "i1", "threadId": "t", "ordinal": 1, "status": "running",
            "updatedAt": "2026-12-22T10:00:00Z", "type": "web_search"});
        let search: TurnItem = serde_json::from_value(search).unwrap();
        turn.run
            .live
            .send(ThreadLive::ItemStarted(Arc::new(search)))
            .unwrap();
        assert_eq!(turn.seen().await, "reply: Searching the web… [Stop]");

        turn.answer(&thread, "Fixed");
        assert_eq!(turn.seen().await, "reply: Fixed");
        assert_eq!(turn.disconnect().await, [""; 0]);
        assert_eq!(turn.left_behind(), 0);
        turn.mgr.shutdown().await;
    }
}

#[tokio::test]
async fn a_normal_message_gets_its_own_progress_message() {
    let mut turn = Turn::new(false).await;
    turn.gateway_event(
        "MESSAGE_CREATE",
        json!({"id": "m-1", "guild_id": "G1", "channel_id": "C1", "content": "fix the build",
            "author": {"id": OWNER, "username": "a"}}),
    );
    let thread = turn.thread().await;
    let first = tokio::time::timeout(TEST_TIMEOUT, turn.calls.recv()).await;
    assert_eq!(first.unwrap().unwrap(), "typing C1");
    assert_eq!(turn.seen().await, "post C1: Working… [Stop]");
    turn.answer(&thread, "Fixed");
    // The answer names no buttons: it never had any.
    assert_eq!(turn.seen().await, "post C1: Fixed [unchanged]");
    assert_eq!(turn.seen().await, "delete 500");
    turn.mgr.shutdown().await;
}

#[tokio::test]
async fn only_the_person_who_asked_can_stop_the_run_in_both_modes() {
    for one_click in [false, true] {
        let mut turn = Turn::new(one_click).await;
        turn.interact(OWNER, "i-1", "/goat fix the build").await;
        turn.thread().await;
        assert_eq!(turn.seen().await, "reply: Working… [Stop]");
        let button = turn.fake.stop_id.lock().unwrap().clone().unwrap();

        turn.interact(OTHER, "i-2", &button).await;
        assert_eq!(
            turn.seen().await,
            "follow-up: Not authorized to stop this run. (private)"
        );
        assert!(turn.run.busy.load(Ordering::SeqCst));
        turn.interact(OWNER, "i-3", &button).await;
        assert_eq!(turn.seen().await, "reply: Stopped.");
        assert!(!turn.run.busy.load(Ordering::SeqCst));
        turn.interact(OWNER, "i-4", &button).await;
        assert_eq!(turn.seen().await, "follow-up: Nothing to stop. (private)");
        assert!(
            turn.inbound.try_recv().is_err(),
            "a press is never a prompt"
        );
        assert_eq!(turn.disconnect().await, [""; 0]);
        turn.mgr.shutdown().await;
    }
}

#[tokio::test]
async fn an_answer_to_a_deleted_reply_becomes_a_follow_up_in_both_modes() {
    for one_click in [false, true] {
        let mut turn = Turn::new(one_click).await;
        turn.interact(OWNER, "i-1", "/goat fix the build").await;
        let thread = turn.thread().await;
        assert_eq!(turn.seen().await, "reply: Working… [Stop]");
        turn.recorded().await;
        turn.fake.refuse((404, 10008, None));
        turn.answer(&thread, "Fixed");
        assert_eq!(turn.seen().await, "reply: Fixed");
        assert!(turn.seen().await.starts_with("follow-up: Fixed"));
        turn.mgr.shutdown().await;
    }
}

/// The first progress write is lost, so it may still land: the reply is cleared, then the answer gets a message of its own.
/// Neither needs the bot to be in the channel.
#[tokio::test]
async fn an_answer_after_a_lost_first_write_clears_the_reply_in_both_modes() {
    for one_click in [false, true] {
        let mut turn = Turn::new(one_click).await;
        turn.fake.bridge_deletes.store(false, Ordering::SeqCst);
        turn.interact(OWNER, "i-1", "/goat fix the build").await;
        let thread = turn.thread().await;
        // Typing comes first, the lost write second.
        turn.fake.refuse_write((502, 0, None));
        assert_eq!(turn.seen().await, "reply: Working… [Stop]");
        turn.answer(&thread, "Fixed");
        if one_click {
            assert_eq!(turn.seen().await, "unknown missing_target");
            assert!(
                turn.seen()
                    .await
                    .starts_with("reply: Live updates have ended.")
            );
        } else {
            assert_eq!(turn.seen().await, "delete reply");
        }
        assert!(turn.seen().await.starts_with("follow-up: Fixed"));
        assert_eq!(turn.disconnect().await, [""; 0]);
        turn.mgr.shutdown().await;
    }
}

/// Anyone in the server may use the bot here, yet nobody unlinked interrupts a full-access run.
#[tokio::test]
async fn an_unlinked_member_stops_with_a_lower_ceiling() {
    let mut turn = Turn::new(true).await;
    let request = crate::discord::DiscordUpdateRoutingRequest {
        connection_id: "dc".into(),
        auth_mode: Some(ChannelAuthMode::Workspace),
        unlinked_runtime_mode_ceiling: Some(RuntimeMode::FullAccess),
        ..Default::default()
    };
    turn.mgr.discord().update_routing(request).unwrap();
    for (user, ceiling) in [("U9", RuntimeMode::Auto), (OWNER, RuntimeMode::FullAccess)] {
        turn.run.busy.store(true, Ordering::SeqCst);
        let send = |id: String, text: String| {
            let frame = json!({"connectionId": "dc", "externalScopeId": "G1", "guildId": "G1",
                "channelId": user, "senderId": user, "text": text, "interactionId": id,
                "interactionToken": TOKEN, "applicationId": APP});
            turn.mgr.supervisor().test_discord_frame(&turn.sink, frame)
        };
        send(format!("{user}-1"), "/goat fix the build".into())
            .await
            .unwrap();
        let mut calls = Vec::new();
        while !calls.contains(&"reply: Working… [Stop]".to_owned()) {
            let call = tokio::time::timeout(TEST_TIMEOUT, turn.calls.recv()).await;
            calls.push(call.unwrap().unwrap());
        }
        let button = turn.fake.stop_id.lock().unwrap().clone().unwrap();
        send(format!("{user}-2"), button).await.unwrap();
        assert_eq!(*turn.run.ceiling.lock().unwrap(), Some(ceiling));
    }
    turn.mgr.shutdown().await;
}

/// The app quits while Discord already has the answer: the next start must not delete it.
#[tokio::test]
async fn quitting_during_an_answer_leaves_nothing_to_clean_up() {
    for one_click in [false, true] {
        let mut turn = Turn::new(one_click).await;
        turn.interact(OWNER, "i-1", "/goat fix the build").await;
        let thread = turn.thread().await;
        assert_eq!(turn.seen().await, "reply: Working… [Stop]");
        turn.recorded().await;
        let _held = turn.fake.hold_next();
        turn.answer(&thread, "Fixed");
        assert_eq!(turn.seen().await, "reply: Fixed");
        turn.mgr.shutdown().await;
        assert_eq!(turn.left_behind(), 0);
    }
}

/// F8: the message of a run cut off by a restart goes, through the command's own reply while that is still known.
#[tokio::test]
async fn a_restart_cleans_up_in_both_modes() {
    for one_click in [false, true] {
        let mut turn = Turn::new(one_click).await;
        turn.interact(OWNER, "i-1", "/goat fix the build").await;
        turn.thread().await;
        assert_eq!(turn.seen().await, "reply: Working… [Stop]");
        turn.recorded().await;
        turn.mgr.shutdown().await;
        assert_eq!(turn.left_behind(), 1);
        turn.mgr.start(turn.sink.clone());
        assert_eq!(turn.seen().await, "delete reply");
        turn.mgr.shutdown().await;
    }
}

/// The bot answers a message the Hub did not confirm: the person reads the answer, and no failure notice.
#[tokio::test]
async fn an_unconfirmed_command_is_answered_in_both_modes() {
    for one_click in [false, true] {
        let mut turn = Turn::new(one_click).await;
        turn.run.inner.unconfirmed.store(true, Ordering::SeqCst);
        if one_click {
            let done = new_command(&turn, "i-1").await;
            assert_eq!(done, Err("Hub writes still active".to_owned()));
        } else {
            turn.interact(OWNER, "i-1", "/goat fix the build").await;
        }
        let thread = turn.thread().await;
        assert_eq!(turn.seen().await, "reply: Working… [Stop]");
        if one_click {
            // A redelivery the Hub turns away says nothing about the message that is being worked on.
            turn.run.inner.refuses.store(true, Ordering::SeqCst);
            assert!(new_command(&turn, "i-1").await.is_err());
            turn.run.inner.refuses.store(false, Ordering::SeqCst);
        }
        turn.answer(&thread, "Fixed");
        assert_eq!(turn.seen().await, "reply: Fixed");
        let store = turn.mgr.discord().store();
        assert!(
            store
                .get_conversation_by_thread(thread.as_str())
                .unwrap()
                .is_some()
        );
        if one_click {
            // The bridge sends it again: the same thread, which knows the message.
            // It does not take the conversation back from a newer one.
            turn.run.inner.unconfirmed.store(false, Ordering::SeqCst);
            new_command(&turn, "i-2").await.unwrap();
            let newer = turn.thread().await;
            assert_ne!(newer, thread);
            new_command(&turn, "i-1").await.unwrap();
            assert_eq!(turn.thread().await, thread);
            assert_eq!(turn.run.inner.accepted.lock().unwrap().len(), 2);
            let store = turn.mgr.discord().store();
            let newest = store.get_conversation_by_thread(newer.as_str());
            assert!(newest.unwrap().is_some());
        }
        assert_eq!(turn.disconnect().await, Vec::<String>::new());
        turn.mgr.shutdown().await;
    }
}

async fn new_command(turn: &Turn, id: &str) -> Result<(), String> {
    let frame = json!({"connectionId": "dc", "externalScopeId": format!("user:{OWNER}"),
        "isDirectMessage": true, "channelId": "D1", "senderId": OWNER, "text": "/new fix the build",
        "interactionId": id, "interactionToken": TOKEN, "applicationId": APP});
    let supervisor = turn.mgr.supervisor();
    supervisor.test_discord_frame(&turn.sink, frame).await
}

#[tokio::test]
async fn discord_bot_retry_stays_unlinked_and_answers_in_the_origin() {
    let mut turn = Turn::new(false).await;
    let events = Arc::new(RecordingAppEventSink::default());
    turn.mgr.set_app_event_sink(events.clone());
    let manager = turn.mgr.discord().clone();
    manager.configure_test_mentions("dc:11:22,dc:11:23");
    let store = manager.store();
    store
        .link_user("dc", "22", "owner", RuntimeMode::FullAccess, None, 1)
        .unwrap();
    let question = json!({"id":"51","type":0,"guild_id":"7","channel_id":"11","thread":{"id":"99"},
        "content":"<@9001> status?", "mentions":[{"id":"9001"}], "author":{"id":"22","bot":true}});
    let inner = turn.run.inner.clone();
    inner.refuses.store(true, Ordering::SeqCst);
    turn.gateway_event("MESSAGE_CREATE", question.clone());
    assert!(turn.seen().await.contains("couldn't confirm delivery"));
    assert!(inner.accepted.lock().unwrap().is_empty());
    let key = "7:11:automation:22";
    assert!(store.get_conversation_by_key("dc", key).unwrap().is_none());
    inner.refuses.store(false, Ordering::SeqCst);
    inner.unconfirmed.store(true, Ordering::SeqCst);
    turn.gateway_event("MESSAGE_CREATE", question.clone());
    let first = recv_with_timeout(&mut turn.inbound).await;
    assert_eq!(first.client_request_id, "discord:dc:51");
    assert_eq!(first.text, "External Discord automation question: status?");
    assert_eq!(first.conversation_key, "7:11:automation:22");
    assert_eq!(first.effective_runtime_mode, RuntimeMode::ApprovalRequired);
    assert!(
        !first.linked
            && goat2_contracts::is_unlinked_external_channel_thread_id(&first.suggested_thread_id)
    );
    let thread = ThreadId::new(first.suggested_thread_id);
    assert_eq!(turn.seen().await, "post 11: Working… [Stop]");
    turn.answer(&thread, "Result");
    assert_eq!(turn.seen().await, "post 11: Result [unchanged]");
    assert_eq!(turn.seen().await, "delete 500");
    turn.gateway.send(json!({"op":7})).unwrap();
    inner.unconfirmed.store(false, Ordering::SeqCst);
    let db =
        rusqlite::Connection::open(turn.dir.path().join("channels/discord/state.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TABLE fault(hit INTEGER);
        CREATE TRIGGER discord_fail_once BEFORE INSERT ON discord_dedup_keys
        WHEN NEW.key_value='51' AND NOT EXISTS(SELECT 1 FROM fault)
        BEGIN INSERT INTO fault VALUES (1); SELECT RAISE(FAIL, 'dedup write failed'); END;",
    )
    .unwrap();
    let mut other = question.clone();
    other["author"]["id"] = json!("23");
    turn.gateway_event("MESSAGE_CREATE", other.clone());
    other["id"] = json!("52");
    turn.gateway_event("MESSAGE_CREATE", other);
    for _ in 0..2 {
        turn.gateway_event("MESSAGE_CREATE", question.clone());
        let retry = recv_with_timeout(&mut turn.inbound).await;
        assert_eq!(retry.existing_thread_id.as_deref(), Some(thread.as_str()));
        assert_eq!(retry.client_request_id, first.client_request_id);
    }
    assert_eq!(inner.accepted.lock().unwrap().len(), 1);
    turn.gateway.send(json!({"op":7})).unwrap();
    turn.gateway_event("MESSAGE_CREATE", question);
    turn.run.busy.store(true, Ordering::SeqCst);
    turn.gateway_event(
        "MESSAGE_CREATE",
        json!({"id":"53","guild_id":"7","channel_id":"11",
        "author":{"id":OWNER},"content":"human"}),
    );
    let human = recv_with_timeout(&mut turn.inbound).await;
    assert_eq!(human.text, "human");
    assert!(human.linked && human.suggested_thread_id != thread.as_str());
    let kind = crate::discord::DiscordDedupKeyKind::MessageId;
    assert!(store.is_duplicate_key("dc", kind, "51", now_ms()).unwrap());
    assert_eq!(turn.seen().await, "post 11: Working… [Stop]");
    let offered = events.snapshot();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].sender_id.as_deref(), Some(OWNER));
    turn.mgr.shutdown().await;
}
