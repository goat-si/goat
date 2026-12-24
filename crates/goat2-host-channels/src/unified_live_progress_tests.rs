//! One Telegram turn through the real runtime, once per connection mode: what the person sees must be the same.

use axum::response::IntoResponse as _;
use goat2_contracts::{ContentStreamKind, ItemId, LogLine, TurnItem};
use goat2_host_api::{StreamingItem, ThreadLive};
use tokio::sync::broadcast;

use super::*;

/// [MockSink] with a run whose live events the test sends.
pub(super) struct RunSink {
    pub(super) inner: Arc<MockSink>,
    pub(super) busy: AtomicBool,
    pub(super) live: broadcast::Sender<ThreadLive>,
    /// What the last Stop was allowed to interrupt.
    pub(super) ceiling: Mutex<Option<RuntimeMode>>,
    /// This host may not show the thread's output.
    pub(super) muted: AtomicBool,
}

#[async_trait]
impl UnifiedChannelInboundSink for RunSink {
    async fn deliver_inbound(
        &self,
        msg: UnifiedInboundMessage,
        accepted: OnAccepted<'_>,
    ) -> Result<ThreadId, String> {
        self.inner.deliver_inbound(msg, accepted).await
    }
    fn subscribe_thread_updates(&self) -> Option<mpsc::UnboundedReceiver<ThreadId>> {
        self.inner.subscribe_thread_updates()
    }
    async fn read_thread_reply_items(
        &self,
        tid: &ThreadId,
        after: u64,
    ) -> Result<ReplyItems, String> {
        self.inner.read_thread_reply_items(tid, after).await
    }
    fn entitlement_credentials(&self) -> Option<(String, String)> {
        self.inner.entitlement_credentials()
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
        Some((self.live.subscribe(), Vec::new()))
    }
    fn live_output_allowed(&self, _: &ThreadId) -> bool {
        !self.muted.load(Ordering::SeqCst)
    }
    async fn interrupt_thread(
        &self,
        _: &ThreadId,
        ceiling: RuntimeMode,
        _: String,
    ) -> Result<bool, String> {
        *self.ceiling.lock().unwrap() = Some(ceiling);
        Ok(self.busy.swap(false, Ordering::SeqCst))
    }
}

pub(super) fn line(seq: u64, event: Value) -> ThreadLive {
    let mut line = json!({"at": "2026-12-22T10:00:00Z", "seq": seq, "v": 1});
    line.as_object_mut()
        .unwrap()
        .extend(event.as_object().unwrap().clone());
    ThreadLive::Line(Arc::new(serde_json::from_value::<LogLine>(line).unwrap()))
}

/// A message call in Telegram's own terms, whichever way it came.
fn visible(uri: &Uri, body: Value) -> (String, Value) {
    let bridge = uri.path() == "/v1/channels/telegram/send";
    if bridge {
        let method = body["method"].as_str().unwrap_or_default().to_owned();
        return (method, body["payload"].clone());
    }
    let method = uri.path().rsplit('/').next().unwrap_or_default().to_owned();
    (method, body)
}

struct Turn {
    mgr: UnifiedBotChannelsManager,
    run: Arc<RunSink>,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    calls: mpsc::UnboundedReceiver<(String, Value)>,
    thread: ThreadId,
    _dir: tempfile::TempDir,
}

impl Turn {
    /// Both servers of a mode are one server: it answers as the Bot API and as the bridge.
    async fn start(one_click: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (tx, calls) = mpsc::unbounded_channel();
        let message = AtomicUsize::new(500);
        let polled = AtomicBool::new(false);
        let state = Arc::new((tx, message, polled));
        let url = spawn_router(Router::new().fallback(any(move |uri: Uri, body: String| {
            let state = state.clone();
            async move {
                let (tx, message, polled) = &*state;
                let bridge = uri.path().starts_with("/v1/");
                let body = serde_json::from_str(&body).unwrap_or(Value::Null);
                let (method, payload) = visible(&uri, body);
                let result = match method.as_str() {
                    "getMe" => json!({"id":777,"is_bot":true,"first_name":"G","username":"GoatBot"}),
                    "getUpdates" if !polled.swap(true, Ordering::SeqCst) => json!([{"update_id":1,"message":{
                        "message_id":88,"chat":{"id":4455,"type":"private","username":"bob"},
                        "from":{"id":4455,"is_bot":false,"first_name":"Bob","username":"bob"},"date":1,"text":"빌드 고쳐줘"}}]),
                    "getUpdates" => {
                        // discipline-allow: test-fixed-sleep the fake Bot API holds an empty poll open, nothing waits for it
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        json!([])
                    }
                    "sendMessage" => json!({"message_id": message.fetch_add(1, Ordering::SeqCst)}),
                    _ => json!(true),
                };
                if method.ends_with("Message") || method.ends_with("Text") || method.contains("Callback")
                    || method.ends_with("Draft") {
                    let _ = tx.send((method, payload.clone()));
                }
                if payload["text"] == "too fast" {
                    let refused = json!({"error": "telegram_upstream_error", "retryAfterSecs": 1});
                    return (StatusCode::TOO_MANY_REQUESTS, Json(refused)).into_response();
                }
                Json(match (bridge, result["message_id"].as_i64()) {
                    (true, Some(id)) => json!({"ok": true, "messageId": id.to_string()}),
                    (true, None) => json!({"ok": true}),
                    _ => json!({"ok": true, "result": result}),
                })
                .into_response()
            }
        })))
        .await;
        let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
        let mgr = build_mgr(dir.path(), d_api, Some(url.clone()), &url)
            .with_outbox_flush_interval(Duration::from_millis(25))
            .with_telegram_poll_timeout_secs(Some(1));
        let creds = one_click.then(|| ("jwt".to_owned(), "node".to_owned()));
        let (inner, mut inbound) = MockSink::new(creds);
        let run = Arc::new(RunSink {
            inner,
            busy: AtomicBool::new(true),
            live: broadcast::channel(64).0,
            ceiling: Mutex::default(),
            muted: AtomicBool::new(false),
        });
        let sink: Arc<dyn UnifiedChannelInboundSink> = run.clone();
        if one_click {
            mgr.telegram()
                .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
                    connection_id: Some("tg".into()),
                    chat_id: "4455".into(),
                    chat_title: None,
                    bot_id: None,
                    bot_username: None,
                    target_bot_id: None,
                    linked_external_user_id: Some("4455".into()),
                    linked_goat_account_id: Some("owner".into()),
                    now_ms: 1,
                })
                .unwrap();
        } else {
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
        }
        mgr.start(sink.clone());
        if one_click {
            let frame = json!({"connectionId":"tg","externalScopeId":"4455",
                "channelId":"4455","senderId":"4455","messageId":"88","updateId":1,"text":"빌드 고쳐줘"});
            mgr.supervisor()
                .test_telegram_frame(&sink, frame)
                .await
                .unwrap();
        }
        let message = tokio::time::timeout(TEST_TIMEOUT, inbound.recv())
            .await
            .unwrap_or_else(|_| panic!("no inbound message, one_click: {one_click}"))
            .unwrap();
        Self {
            mgr,
            run,
            sink,
            calls,
            thread: ThreadId::new(message.suggested_thread_id),
            _dir: dir,
        }
    }

    async fn call(&mut self) -> (String, Value) {
        tokio::time::timeout(TEST_TIMEOUT * 2, self.calls.recv())
            .await
            .expect("a Telegram call")
            .unwrap()
    }

    /// The next call as method, message id and text. The answer's own fields differ per mode.
    async fn seen(&mut self) -> (String, i64, String) {
        let (method, payload) = self.call().await;
        let text = payload["text"].as_str().unwrap_or_default().trim();
        (
            method,
            payload["message_id"].as_i64().unwrap_or_default(),
            text.to_owned(),
        )
    }

    fn emit(&self, event: ThreadLive) {
        self.run.live.send(event).unwrap();
    }
}

fn seen(method: &str, id: i64, text: &str) -> (String, i64, String) {
    (method.to_owned(), id, text.to_owned())
}

/// F7: the progress message leaves after the answer arrived, although the run's finish line comes first.
#[tokio::test]
async fn a_telegram_turn_looks_the_same_in_both_modes() {
    for one_click in [false, true] {
        let mut turn = Turn::start(one_click).await;
        assert_eq!(turn.seen().await, seen("sendMessage", 0, "작업하는 중…"));
        let search = json!({"id":"i1","threadId":"t","ordinal":1,"status":"running",
            "updatedAt":"2026-12-22T10:00:00Z","type":"web_search"});
        let search: TurnItem = serde_json::from_value(search).unwrap();
        turn.emit(ThreadLive::ItemStarted(Arc::new(search)));
        assert_eq!(
            turn.seen().await,
            seen("editMessageText", 500, "웹을 검색하는 중…")
        );

        turn.run.busy.store(false, Ordering::SeqCst);
        let finish = json!({"type":"run.finished","runId":"r","outcome":"completed"});
        turn.emit(line(5, finish));
        // discipline-allow: test-fixed-sleep the gap between a finish line and its answer: the message must not leave in it
        tokio::time::sleep(Duration::from_millis(700)).await;
        let note = json!({"type":"user.notified","runId":"r","kind":"result","text":"고쳤어요"});
        turn.emit(line(6, note));
        turn.run.inner.emit_bot_reply(&turn.thread, 6, "고쳤어요");
        assert_eq!(turn.seen().await, seen("sendMessage", 0, "고쳤어요"));
        assert_eq!(turn.seen().await, seen("deleteMessage", 500, ""));
        turn.mgr.shutdown().await;
    }
}

#[tokio::test]
async fn stop_ends_the_run_and_the_message_says_so_in_both_modes() {
    for one_click in [false, true] {
        let mut turn = Turn::start(one_click).await;
        let (_, posted) = turn.call().await;
        let button = &posted["reply_markup"]["inline_keyboard"][0][0];
        let data = button["callback_data"].as_str().unwrap().to_owned();
        if one_click {
            let frame = json!({"connectionId":"tg","externalScopeId":"4455",
                "channelId":"4455","senderId":"4455","messageId":"500","updateId":2,
                "callbackQueryId":"cb-1","text":data});
            turn.mgr
                .supervisor()
                .test_telegram_frame(&turn.sink, frame)
                .await
                .unwrap();
            let mut calls = [turn.seen().await, turn.seen().await];
            calls.sort();
            let expected = [
                seen("answerCallbackQuery", 0, "Stopped."),
                seen("editMessageText", 500, "중지했어요."),
            ];
            assert_eq!(calls, expected);
            assert!(!turn.run.busy.load(Ordering::SeqCst));
        }
        // Disconnecting takes a live message along; a stopped one stays.
        turn.mgr
            .supervisor()
            .stop_connection(ChannelPlatform::Telegram, "tg")
            .await;
        let last = turn.calls.try_recv().map(|(method, _)| method);
        let expected = (!one_click).then(|| "deleteMessage".to_owned());
        assert_eq!(last.ok(), expected);
        turn.mgr.shutdown().await;
    }
}

impl Turn {
    /// A piece of an assistant message, streamed.
    fn write(&self, item: &str, offset: u64, text: &str) {
        self.emit(ThreadLive::Text {
            item_id: ItemId::new(item),
            stream: 1,
            offset,
            stream_kind: ContentStreamKind::AssistantText,
            text: text.into(),
        });
    }

    fn written(&self, item: &str) {
        self.emit(ThreadLive::TextDone {
            item_id: ItemId::new(item),
        });
    }

    /// The next draft. The progress message goes on changing beside it.
    async fn draft(&mut self) -> Value {
        loop {
            let (method, payload) = self.call().await;
            if method == "sendMessageDraft" {
                return payload;
            }
        }
    }

    /// No call but the progress message's own.
    async fn no_draft(&mut self) {
        // discipline-allow: test-fixed-sleep nothing announces a draft that is not sent; two shared cadences pass
        tokio::time::sleep(Duration::from_secs(5)).await;
        while let Ok((method, payload)) = self.calls.try_recv() {
            assert_ne!(method, "sendMessageDraft", "{payload}");
        }
    }
}

#[tokio::test]
async fn a_linked_person_reads_the_answer_as_a_draft_while_it_is_written() {
    let mut turn = Turn::start(true).await;
    assert_eq!(turn.seen().await, seen("sendMessage", 0, "작업하는 중…"));
    turn.write("a", 0, "**고쳤**어");
    let first = turn.draft().await;
    let id = first["draft_id"].as_u64().unwrap();
    assert!(id > 0);
    // The bridge refuses any other field.
    let expected =
        json!({"chat_id": "4455", "draft_id": id, "text": "<b>고쳤</b>어", "parse_mode": "HTML"});
    assert_eq!(first, expected);
    turn.write("a", 7, ":mark[요]{rank=1}");
    let second = turn.draft().await;
    assert_eq!(
        (&second["draft_id"], &second["text"]),
        (&json!(id), &json!("<b>고쳤</b>어요"))
    );
    turn.written("a");

    // The next message has a draft of its own, and one that says nothing has none.
    turn.write("quiet", 0, "NO_REPLY");
    turn.no_draft().await;
    turn.written("quiet");
    turn.write("b", 0, "끝");
    let other = turn.draft().await;
    assert_ne!(other["draft_id"], json!(id));
    assert_eq!(other["text"], "끝");
    turn.mgr.shutdown().await;
}

#[tokio::test]
async fn drafts_end_when_telegram_asks_to_slow_down_and_the_answer_still_arrives() {
    let mut turn = Turn::start(true).await;
    turn.call().await;
    turn.write("a", 0, "too fast");
    turn.draft().await;
    turn.write("a", 8, ", more");
    turn.no_draft().await;
    turn.run.busy.store(false, Ordering::SeqCst);
    turn.run.inner.emit_bot_reply(&turn.thread, 6, "answer");
    while turn.seen().await != seen("sendMessage", 0, "answer") {}
    turn.mgr.shutdown().await;
}

#[tokio::test]
async fn output_this_host_may_not_show_is_no_draft() {
    let mut turn = Turn::start(true).await;
    turn.call().await;
    turn.run.muted.store(true, Ordering::SeqCst);
    turn.write("a", 0, "secret");
    turn.no_draft().await;
    turn.mgr.shutdown().await;
}
