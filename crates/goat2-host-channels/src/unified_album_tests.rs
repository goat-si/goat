//! Albums through the real polling loop: one turn for all parts, and nothing lost when the host stopped half way.

use super::*;

fn part(id: i64, group: Option<&str>, text: &str) -> Value {
    let mut message = json!({"message_id": id, "chat": {"id": 7, "type": "private"}, "date": 1, "text": text,
        "from": {"id": 7, "is_bot": false, "first_name": "Ann"}});
    if let Some(group) = group {
        message["media_group_id"] = json!(group);
    }
    json!({"update_id": id, "message": message})
}

/// A Bot API that keeps every update until a poll confirms it. Counts the polls.
async fn telegram(updates: Vec<Value>, polls: Arc<AtomicUsize>) -> String {
    spawn_router(Router::new().fallback(any(move |uri: Uri, body: String| {
        let (updates, polls) = (updates.clone(), polls.clone());
        async move {
            let body: Value = serde_json::from_str(&body).unwrap_or_default();
            let result = match uri.path().rsplit('/').next() {
                Some("getMe") => {
                    json!({"id":777,"is_bot":true,"first_name":"G","username":"GoatBot"})
                }
                Some("getUpdates") => {
                    polls.fetch_add(1, Ordering::SeqCst);
                    let offset = body["offset"].as_i64().unwrap_or_default();
                    let left = |update: &&Value| update["update_id"].as_i64() >= Some(offset);
                    let left: Vec<_> = updates.iter().filter(left).cloned().collect();
                    if left.is_empty() {
                        // discipline-allow: test-fixed-sleep the fake Bot API holds an empty poll open, nothing waits for it
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    json!(left)
                }
                Some("sendMessage") => json!({"message_id": 500}),
                _ => json!(true),
            };
            Json(json!({"ok": true, "result": result}))
        }
    })))
    .await
}

struct Polling {
    mgr: UnifiedBotChannelsManager,
    inbox: mpsc::UnboundedReceiver<UnifiedInboundMessage>,
    polls: Arc<AtomicUsize>,
    _dir: tempfile::TempDir,
}

impl Polling {
    async fn start(updates: Vec<Value>, delivered: &[i64]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let polls = Arc::new(AtomicUsize::new(0));
        let url = telegram(updates, polls.clone()).await;
        let (discord, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
        let mgr = build_mgr(dir.path(), discord, Some(url.clone()), &url)
            .with_telegram_poll_timeout_secs(Some(1));
        let request = crate::telegram::TelegramConfigureByobRequest {
            connection_id: Some("tg".into()),
            enabled: true,
            auth_mode: Some(ChannelAuthMode::Workspace),
            channel_scope: Some(ChannelScope::All),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
            credentials: Some(ChannelCredentialsInput {
                bot_token: Some(SecretPlaintext::new("777:fake")),
                ..Default::default()
            }),
            ..Default::default()
        };
        mgr.telegram().configure_byob(request).await.unwrap();
        let store = mgr.telegram().store();
        store
            .record_dedup_keys("tg", delivered.iter().copied(), None, now_ms())
            .unwrap();
        let (sink, inbox) = MockSink::new(None);
        mgr.start(sink);
        Self {
            mgr,
            inbox,
            polls,
            _dir: dir,
        }
    }

    /// The next turn's text and request id.
    async fn turn(&mut self) -> (String, String) {
        let message = tokio::time::timeout(TEST_TIMEOUT * 2, self.inbox.recv())
            .await
            .expect("an inbound message")
            .unwrap();
        (
            channel_body(&message).to_owned(),
            message.client_request_id.clone(),
        )
    }
}

#[tokio::test]
async fn an_album_is_one_turn_and_a_later_message_waits_behind_it() {
    let updates = vec![
        part(10, Some("g"), "first"),
        part(11, Some("g"), "second"),
        part(12, None, "later"),
    ];
    let mut chat = Polling::start(updates, &[]).await;
    let album = ("first\nsecond".to_owned(), "telegram:tg:10+1".to_owned());
    assert_eq!(chat.turn().await, album);
    assert_eq!(chat.turn().await.0, "later");
    // An open album is polled for a few times a second at most.
    let polls = chat.polls.load(Ordering::SeqCst);
    assert!(polls <= 20, "{polls} polls");
    // Every part is recorded, not only the first.
    for id in 10..=12 {
        let store = chat.mgr.telegram().store();
        let known = async {
            while !store
                .is_duplicate_event("tg", Some(id), None, now_ms())
                .unwrap()
            {
                // discipline-allow: test-fixed-sleep a step of a bounded poll until the update is recorded
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(TEST_TIMEOUT, known).await.unwrap();
    }
    chat.mgr.shutdown().await;
}

/// The host stopped after it delivered three parts and before it confirmed them; the fourth came meanwhile.
#[tokio::test]
async fn a_part_that_came_after_a_restart_is_its_own_turn() {
    let updates = (10..14)
        .map(|id| part(id, Some("g"), &format!("part {id}")))
        .collect();
    let mut chat = Polling::start(updates, &[10, 11, 12]).await;
    let last = ("part 13".to_owned(), "telegram:tg:13".to_owned());
    assert_eq!(chat.turn().await, last);
    chat.mgr.shutdown().await;
    assert!(chat.inbox.try_recv().is_err());
}
