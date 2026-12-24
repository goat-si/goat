use super::*;
use crate::unified_runtime::HubConnector;

struct FirstDelivery {
    telegram: Arc<TelegramChannelManager>,
    accepted: Arc<MockSink>,
}

#[async_trait]
impl UnifiedChannelInboundSink for FirstDelivery {
    async fn deliver_inbound(
        &self,
        msg: UnifiedInboundMessage,
        accepted: OnAccepted<'_>,
    ) -> Result<ThreadId, String> {
        // The host captures channel routes inside delivery, before dedup commits.
        let route = self
            .telegram
            .store()
            .get_conversation_by_key(&msg.connection_id, &msg.conversation_key)
            .unwrap();
        assert_eq!(
            route.map(|c| c.thread_id).as_ref(),
            Some(&msg.suggested_thread_id),
            "first message must be included in the Hub seal"
        );
        self.accepted.deliver_inbound(msg, accepted).await
    }
}

struct MovedTelegram {
    attempts: mpsc::UnboundedSender<UnifiedInboundMessage>,
    refuse_once: AtomicBool,
}

#[async_trait]
impl HubConnector for MovedTelegram {
    async fn inbound(&self, msg: &UnifiedInboundMessage) -> Result<Option<ThreadId>, String> {
        // First message creates a local conversation. Subsequent messages use its Hub route.
        let Some(id) = &msg.existing_thread_id else {
            return Ok(None);
        };
        self.attempts.send(msg.clone()).unwrap();
        if !msg.attachments.is_empty() || self.refuse_once.swap(false, Ordering::SeqCst) {
            return Err("Hub channel connector unavailable".into());
        }
        Ok(Some(ThreadId::new(id)))
    }
}

fn telegram_update(id: i64) -> Value {
    let mut msg = json!({"message_id":id,"chat":{"id":42,"type":"private"},
        "from":{"id":42,"is_bot":false,"first_name":"Bob"},"date":1700000000});
    if id == 504 {
        msg["text"] = json!("next message");
    } else {
        msg["photo"] = json!([{"file_id":"photo","width":100,"height":100}]);
        if id == 502 {
            msg["caption"] = json!("caption");
        }
    }
    json!({"update_id":id,"message":msg})
}

#[tokio::test]
async fn telegram_hub_photo_retries_transient_failure_then_advances_to_text() {
    let dir = tempfile::tempdir().unwrap();
    let (polls, mut offsets) = mpsc::unbounded_channel();
    let api = spawn_router(Router::new().fallback(any(move |uri: Uri, body: String| {
        let polls = polls.clone();
        async move {
            let result = if uri.path().ends_with("/getMe") {
                json!({"id":777,"is_bot":true,"first_name":"TG","username":"GoatTgBot"})
            } else if uri.path().ends_with("/getFile") {
                json!({"file_id":"photo","file_size":1024,"file_path":"photos/p.jpg"})
            } else if uri.path().ends_with("/getUpdates") {
                let offset = serde_json::from_str::<Value>(&body).unwrap()["offset"]
                    .as_i64()
                    .unwrap();
                let _ = polls.send(offset);
                if offset >= 505 {
                    return std::future::pending().await;
                }
                Value::Array(
                    (501..=504)
                        .filter(|id| *id >= offset)
                        .map(telegram_update)
                        .collect(),
                )
            } else {
                json!(true)
            };
            Json(json!({"ok":true,"result":result}))
        }
    })))
    .await;
    let (discord, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), discord, Some(api), "http://127.0.0.1:1");
    mgr.handle_op(
        BotChannelOp::ConfigureByob {
            platform: ChannelPlatform::Telegram,
            connection_id: Some("tg".into()),
            enabled: true,
            auth_mode: Some(ChannelAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
            channel_scope: Some(ChannelScope::All),
            allowed_scope_ids: None,
            bot_bindings: None,
            credentials: Some(ChannelCredentialsInput {
                bot_token: Some(SecretPlaintext::new("123456:TG_BYOB_CANARY")),
                ..Default::default()
            }),
        },
        test_ctx(),
    )
    .await
    .unwrap();
    let (attempts, mut hub) = mpsc::unbounded_channel();
    mgr.supervisor().set_hub_connector(Arc::new(MovedTelegram {
        attempts,
        refuse_once: AtomicBool::new(true),
    }));
    let (sink, mut local) = MockSink::new(None);
    mgr.start(Arc::new(FirstDelivery {
        telegram: mgr.telegram().clone(),
        accepted: sink,
    }));
    tokio::time::timeout(TEST_TIMEOUT, async {
        let first = local.recv().await.unwrap();
        assert_eq!(first.attachments.len(), 1);
        let photo = hub.recv().await.unwrap();
        assert!(
            photo.attachments.is_empty(),
            "Hub cannot admit a Telegram download URL"
        );
        assert_eq!(photo.client_request_id, "telegram:tg:502");
        assert!(channel_body(&photo).starts_with("caption"));
        assert!(channel_body(&photo).contains("Attachment unavailable"));
        assert!(!photo.text.contains("TG_BYOB_CANARY"));
        let retry = hub.recv().await.unwrap();
        assert_eq!(retry.client_request_id, photo.client_request_id);
        assert_eq!(retry.text, photo.text);
        let bare = hub.recv().await.unwrap();
        assert!(bare.attachments.is_empty());
        assert!(channel_body(&bare).contains("Attachment unavailable"));
        let text = hub.recv().await.unwrap();
        assert_eq!(channel_body(&text), "next message");
        assert_eq!(
            text.existing_thread_id.as_ref(),
            Some(&first.suggested_thread_id)
        );
        assert_eq!(offsets.recv().await, Some(0));
        assert!(offsets.recv().await.unwrap() <= 502);
        assert_eq!(offsets.recv().await, Some(505));
        assert_eq!(
            mgr.telegram()
                .store()
                .get_connection("tg")
                .unwrap()
                .unwrap()
                .polling_offset,
            505
        );
        assert!(local.try_recv().is_err());
    })
    .await
    .unwrap();
    mgr.shutdown().await;
}

struct RefusingDiscord(mpsc::UnboundedSender<String>);

#[async_trait]
impl HubConnector for RefusingDiscord {
    async fn inbound(&self, msg: &UnifiedInboundMessage) -> Result<Option<ThreadId>, String> {
        self.0.send(msg.client_request_id.clone()).unwrap();
        Err("Hub channel connector unavailable".into())
    }
}

#[tokio::test]
async fn discord_gateway_hub_refusal_replies_to_original_without_committing_input() {
    let dir = tempfile::tempdir().unwrap();
    let (mgr, mut sent) = discord_gateway_manager(dir.path()).await;
    let (attempts, mut attempted) = mpsc::unbounded_channel();
    mgr.supervisor()
        .set_hub_connector(Arc::new(RefusingDiscord(attempts)));
    let (sink, mut local) = MockSink::new(None);
    mgr.start(sink);
    let key = tokio::time::timeout(TEST_TIMEOUT, attempted.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(key, "discord:disc-byob:msg-42");
    let reply = tokio::time::timeout(TEST_TIMEOUT, sent.recv())
        .await
        .expect("missing Discord failure notice after Hub refusal")
        .unwrap();
    assert_eq!(reply.channel_id, "CH200");
    assert_eq!(reply.reply_to_message_id.as_deref(), Some("msg-42"));
    assert_eq!(
        reply.content,
        "GOAT couldn't confirm delivery. If you don't get a reply, please try again."
    );
    assert!(
        !mgr.discord()
            .store()
            .is_duplicate_key(
                "disc-byob",
                crate::discord::DiscordDedupKeyKind::MessageId,
                "msg-42",
                now_ms(),
            )
            .unwrap()
    );
    assert!(local.try_recv().is_err());
    mgr.shutdown().await;
}
