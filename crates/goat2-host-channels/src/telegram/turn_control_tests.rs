//! Deterministic unit tests for Telegram typing indicator lifecycle, cancellation,
//! inline `Stop` button `reply_markup`, and authorized vs unauthorized callback handling.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{ChannelAuthMode, RuntimeMode, ThreadId};

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
struct TypingCall {
    connection_id: String,
    chat_id: String,
    message_thread_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StatusSendCall {
    connection_id: String,
    chat_id: String,
    message_thread_id: Option<i64>,
    text: String,
    reply_markup: InlineKeyboardMarkup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StatusEditCall {
    connection_id: String,
    chat_id: String,
    message_id: i64,
    text: String,
    reply_markup: InlineKeyboardMarkup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CallbackAnswerCall {
    callback_query_id: String,
    text: Option<String>,
    show_alert: bool,
}

struct MockTurnTransport {
    typing_calls: Mutex<Vec<TypingCall>>,
    status_sends: Mutex<Vec<StatusSendCall>>,
    status_edits: Mutex<Vec<StatusEditCall>>,
    status_deletes: Mutex<Vec<i64>>,
    callback_answers: Mutex<Vec<CallbackAnswerCall>>,
    next_msg_id: AtomicI64,
    typing_result: Mutex<TypingSendResult>,
    notify_status_sent: tokio::sync::Notify,
    notify_typing: tokio::sync::Notify,
}

impl Default for MockTurnTransport {
    fn default() -> Self {
        Self {
            typing_calls: Mutex::new(Vec::new()),
            status_sends: Mutex::new(Vec::new()),
            status_edits: Mutex::new(Vec::new()),
            status_deletes: Mutex::new(Vec::new()),
            callback_answers: Mutex::new(Vec::new()),
            next_msg_id: AtomicI64::new(500),
            typing_result: Mutex::new(TypingSendResult::Sent),
            notify_status_sent: tokio::sync::Notify::new(),
            notify_typing: tokio::sync::Notify::new(),
        }
    }
}

#[async_trait]
impl TelegramTurnTransport for MockTurnTransport {
    async fn send_typing(
        &self,
        connection_id: &str,
        chat_id: &str,
        message_thread_id: Option<i64>,
    ) -> TypingSendResult {
        self.typing_calls.lock().unwrap().push(TypingCall {
            connection_id: connection_id.to_owned(),
            chat_id: chat_id.to_owned(),
            message_thread_id,
        });
        self.notify_typing.notify_waiters();
        *self.typing_result.lock().unwrap()
    }

    async fn send_stop_status_message(
        &self,
        connection_id: &str,
        chat_id: &str,
        message_thread_id: Option<i64>,
        text: &str,
        reply_markup: InlineKeyboardMarkup,
    ) -> Option<i64> {
        let id = self.next_msg_id.fetch_add(1, Ordering::SeqCst);
        self.status_sends.lock().unwrap().push(StatusSendCall {
            connection_id: connection_id.to_owned(),
            chat_id: chat_id.to_owned(),
            message_thread_id,
            text: text.to_owned(),
            reply_markup,
        });
        self.notify_status_sent.notify_waiters();
        Some(id)
    }

    async fn edit_status_message(
        &self,
        connection_id: &str,
        chat_id: &str,
        message_id: i64,
        text: &str,
        reply_markup: InlineKeyboardMarkup,
    ) {
        self.status_edits.lock().unwrap().push(StatusEditCall {
            connection_id: connection_id.to_owned(),
            chat_id: chat_id.to_owned(),
            message_id,
            text: text.to_owned(),
            reply_markup,
        });
    }

    async fn delete_status_message(&self, _connection_id: &str, _chat_id: &str, message_id: i64) {
        self.status_deletes.lock().unwrap().push(message_id);
    }

    async fn answer_callback_query(
        &self,
        _connection_id: &str,
        _chat_id: &str,
        callback_query_id: &str,
        text: Option<&str>,
        show_alert: bool,
    ) {
        self.callback_answers
            .lock()
            .unwrap()
            .push(CallbackAnswerCall {
                callback_query_id: callback_query_id.to_owned(),
                text: text.map(str::to_owned),
                show_alert,
            });
    }
}

fn sample_turn(
    chat_id: &str,
    thread_id: Option<i64>,
    user_id: &str,
    tid: &str,
) -> StartTelegramTurnRequest {
    StartTelegramTurnRequest {
        connection_id: "tg-conn-1".into(),
        conversation_key: build_conversation_key(chat_id, normalize_message_thread_id(thread_id)),
        chat_id: chat_id.into(),
        message_thread_id: thread_id,
        initiator_user_id: user_id.into(),
        thread_id: ThreadId::new(tid),
    }
}

#[tokio::test(start_paused = true)]
async fn typing_repeats_periodically_posts_stop_button_and_cancels_cleanly_on_turn_end() {
    let tracker = Arc::new(TelegramTurnTracker::new(TelegramTurnConfig {
        typing_interval: Duration::from_secs(4),
        stop_button_delay: Duration::from_secs(1),
        max_typing_duration: Duration::from_secs(60),
        max_active_turns: 16,
    }));
    let transport = Arc::new(MockTurnTransport::default());
    let running = Arc::new(AtomicBool::new(true));
    let running_cb = running.clone();

    let token = tracker
        .start_turn(
            sample_turn("-100123", Some(42), "u-alice", "thr_tg_1"),
            transport.clone(),
            move |_| {
                let r = running_cb.clone();
                async move { r.load(Ordering::SeqCst) }
            },
        )
        .unwrap();

    // Immediate tick 0 sends typing with topic 42.
    tokio::task::yield_now().await;
    assert_eq!(transport.typing_calls.lock().unwrap().len(), 1);
    assert_eq!(
        transport.typing_calls.lock().unwrap()[0].message_thread_id,
        Some(42)
    );
    assert!(transport.status_sends.lock().unwrap().is_empty());

    // After 1s, posts inline Stop button bound to opaque token.
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    {
        let sends = transport.status_sends.lock().unwrap();
        assert_eq!(sends.len(), 1);
        assert_eq!(sends[0].message_thread_id, Some(42));
        let btn = &sends[0].reply_markup.inline_keyboard[0][0];
        assert_eq!(btn.text, "Stop");
        assert_eq!(
            btn.callback_data.as_deref(),
            Some(format!("goat:stop:{token}").as_str())
        );
    }

    // Advance 4s twice -> 2 more periodic typing ticks (at t=4s and t=8s).
    tokio::time::advance(Duration::from_secs(4)).await;
    tokio::task::yield_now().await;
    assert_eq!(transport.typing_calls.lock().unwrap().len(), 2);

    tokio::time::advance(Duration::from_secs(4)).await;
    tokio::task::yield_now().await;
    assert_eq!(transport.typing_calls.lock().unwrap().len(), 3);

    // Finish turn -> deletes status message and stops typing loop permanently (no runaway loops).
    running.store(false, Ordering::SeqCst);
    let dyn_transport: Arc<dyn TelegramTurnTransport> = transport.clone();
    tracker.finish_thread("thr_tg_1", &dyn_transport).await;
    assert_eq!(tracker.active_count(), 0);
    assert_eq!(*transport.status_deletes.lock().unwrap(), vec![500]);

    let count_after_finish = transport.typing_calls.lock().unwrap().len();
    tokio::time::advance(Duration::from_secs(30)).await;
    tokio::task::yield_now().await;
    assert_eq!(
        transport.typing_calls.lock().unwrap().len(),
        count_after_finish
    );
}

#[tokio::test(start_paused = true)]
async fn stop_callback_authorizes_same_user_and_fails_closed_on_foreign_or_unauthorized_callbacks()
{
    let tracker = Arc::new(TelegramTurnTracker::new(TelegramTurnConfig {
        typing_interval: Duration::from_secs(4),
        stop_button_delay: Duration::ZERO,
        max_typing_duration: Duration::from_secs(60),
        max_active_turns: 16,
    }));
    let transport = Arc::new(MockTurnTransport::default());
    let dyn_transport: Arc<dyn TelegramTurnTransport> = transport.clone();

    let token = tracker
        .start_turn(
            sample_turn("-100999", Some(7), "u-owner", "thr_tg_stop"),
            transport.clone(),
            |_| async { true },
        )
        .unwrap();

    // Let immediate typing + zero-delay Stop status message complete.
    tokio::time::advance(Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    assert_eq!(transport.status_sends.lock().unwrap().len(), 1);

    let interrupted_threads = Arc::new(Mutex::new(Vec::<(ThreadId, RuntimeMode)>::new()));

    // 1. Foreign/unknown callback token -> fail-closed, zero interrupts, active turn untouched.
    let foreign = tracker
        .handle_stop_callback(
            StopCallbackRequest {
                connection_id: "tg-conn-1".into(),
                chat_id: "-100999".into(),
                normalized_message_thread_id: Some(7),
                user_id: "u-owner".into(),
                callback_query_id: "cbq-foreign".into(),
                callback_data: "goat:stop:00000000000000000000000000000000".into(),
                callback_message_id: Some(500),
                stop_ceiling: RuntimeMode::FullAccess,
            },
            &dyn_transport,
            {
                let log = interrupted_threads.clone();
                move |tid, ceiling, _| async move {
                    log.lock().unwrap().push((tid, ceiling));
                    Ok(true)
                }
            },
        )
        .await;
    assert_eq!(foreign, StopCallbackOutcome::UnknownOrExpired);
    assert!(interrupted_threads.lock().unwrap().is_empty());
    assert_eq!(tracker.active_count(), 1);

    // 2. Different user in same group/topic -> fail-closed (Unauthorized), active turn untouched.
    let wrong_user = tracker
        .handle_stop_callback(
            StopCallbackRequest {
                connection_id: "tg-conn-1".into(),
                chat_id: "-100999".into(),
                normalized_message_thread_id: Some(7),
                user_id: "u-intruder".into(),
                callback_query_id: "cbq-intruder".into(),
                callback_data: format!("goat:stop:{token}"),
                callback_message_id: Some(500),
                stop_ceiling: RuntimeMode::FullAccess,
            },
            &dyn_transport,
            {
                let log = interrupted_threads.clone();
                move |tid, ceiling, _| async move {
                    log.lock().unwrap().push((tid, ceiling));
                    Ok(true)
                }
            },
        )
        .await;
    assert_eq!(wrong_user, StopCallbackOutcome::Unauthorized);
    assert!(interrupted_threads.lock().unwrap().is_empty());
    assert_eq!(tracker.active_count(), 1);

    // 3. Wrong forum topic -> fail-closed (Unauthorized).
    let wrong_topic = tracker
        .handle_stop_callback(
            StopCallbackRequest {
                connection_id: "tg-conn-1".into(),
                chat_id: "-100999".into(),
                normalized_message_thread_id: Some(99),
                user_id: "u-owner".into(),
                callback_query_id: "cbq-wrong-topic".into(),
                callback_data: format!("goat:stop:{token}"),
                callback_message_id: Some(500),
                stop_ceiling: RuntimeMode::FullAccess,
            },
            &dyn_transport,
            {
                let log = interrupted_threads.clone();
                move |tid, ceiling, _| async move {
                    log.lock().unwrap().push((tid, ceiling));
                    Ok(true)
                }
            },
        )
        .await;
    assert_eq!(wrong_topic, StopCallbackOutcome::Unauthorized);
    assert!(interrupted_threads.lock().unwrap().is_empty());

    // 4. Wrong chat -> fail-closed (Unauthorized).
    let wrong_chat = tracker
        .handle_stop_callback(
            StopCallbackRequest {
                connection_id: "tg-conn-1".into(),
                chat_id: "-100888".into(),
                normalized_message_thread_id: Some(7),
                user_id: "u-owner".into(),
                callback_query_id: "cbq-wrong-chat".into(),
                callback_data: format!("goat:stop:{token}"),
                callback_message_id: Some(500),
                stop_ceiling: RuntimeMode::FullAccess,
            },
            &dyn_transport,
            {
                let log = interrupted_threads.clone();
                move |tid, ceiling, _| async move {
                    log.lock().unwrap().push((tid, ceiling));
                    Ok(true)
                }
            },
        )
        .await;
    assert_eq!(wrong_chat, StopCallbackOutcome::Unauthorized);
    assert!(interrupted_threads.lock().unwrap().is_empty());

    // 4b. Missing callback_message_id when status message was sent -> fail-closed (Unauthorized).
    let missing_msg_id = tracker
        .handle_stop_callback(
            StopCallbackRequest {
                connection_id: "tg-conn-1".into(),
                chat_id: "-100999".into(),
                normalized_message_thread_id: Some(7),
                user_id: "u-owner".into(),
                callback_query_id: "cbq-no-mid".into(),
                callback_data: format!("goat:stop:{token}"),
                callback_message_id: None,
                stop_ceiling: RuntimeMode::FullAccess,
            },
            &dyn_transport,
            |_, _, _| async { Ok(true) },
        )
        .await;
    assert_eq!(missing_msg_id, StopCallbackOutcome::Unauthorized);
    assert_eq!(tracker.active_count(), 1);

    // 4c. Host refusal (e.g., RuntimeModeEscalationDenied) -> restores active turn, keeps typing
    // alive, does not clear the Stop button, and returns Unauthorized with an alert.
    let refused = tracker
        .handle_stop_callback(
            StopCallbackRequest {
                connection_id: "tg-conn-1".into(),
                chat_id: "-100999".into(),
                normalized_message_thread_id: Some(7),
                user_id: "u-owner".into(),
                callback_query_id: "cbq-refused".into(),
                callback_data: format!("goat:stop:{token}"),
                callback_message_id: Some(500),
                stop_ceiling: RuntimeMode::Auto,
            },
            &dyn_transport,
            |_, _, _| async { Err("runtime_mode_escalation_denied".to_owned()) },
        )
        .await;
    assert_eq!(refused, StopCallbackOutcome::Unauthorized);
    assert_eq!(tracker.active_count(), 1);
    assert!(transport.status_edits.lock().unwrap().is_empty());
    let typing_before = transport.typing_calls.lock().unwrap().len();
    tokio::time::advance(Duration::from_secs(4)).await;
    tokio::task::yield_now().await;
    assert_eq!(
        transport.typing_calls.lock().unwrap().len(),
        typing_before + 1
    );

    // 5. Authorized same-user / same-chat / same-topic Stop -> interrupts & clears inline keyboard.
    let authorized = tracker
        .handle_stop_callback(
            StopCallbackRequest {
                connection_id: "tg-conn-1".into(),
                chat_id: "-100999".into(),
                normalized_message_thread_id: Some(7),
                user_id: "u-owner".into(),
                callback_query_id: "cbq-ok".into(),
                callback_data: format!("goat:stop:{token}"),
                callback_message_id: Some(500),
                stop_ceiling: RuntimeMode::Auto,
            },
            &dyn_transport,
            {
                let log = interrupted_threads.clone();
                move |tid, ceiling, _| async move {
                    log.lock().unwrap().push((tid, ceiling));
                    Ok(true)
                }
            },
        )
        .await;
    assert_eq!(
        authorized,
        StopCallbackOutcome::Stopped {
            thread_id: ThreadId::new("thr_tg_stop"),
            interrupted: true,
        }
    );
    assert_eq!(tracker.active_count(), 0);
    assert_eq!(
        *interrupted_threads.lock().unwrap(),
        vec![(ThreadId::new("thr_tg_stop"), RuntimeMode::Auto)]
    );
    {
        let edits = transport.status_edits.lock().unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].message_id, 500);
        assert_eq!(edits[0].text, "Stopped.");
        assert!(edits[0].reply_markup.inline_keyboard.is_empty());
    }

    // 6. Single-use token replay -> fail-closed (UnknownOrExpired) with no second interrupt.
    let replay = tracker
        .handle_stop_callback(
            StopCallbackRequest {
                connection_id: "tg-conn-1".into(),
                chat_id: "-100999".into(),
                normalized_message_thread_id: Some(7),
                user_id: "u-owner".into(),
                callback_query_id: "cbq-replay".into(),
                callback_data: format!("goat:stop:{token}"),
                callback_message_id: Some(500),
                stop_ceiling: RuntimeMode::Auto,
            },
            &dyn_transport,
            |_, _, _| async { Ok(true) },
        )
        .await;
    assert_eq!(replay, StopCallbackOutcome::UnknownOrExpired);
    assert_eq!(interrupted_threads.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn precheck_stop_callback_enforces_linked_revocation_and_workspace_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = TelegramChannelManager::open_in_memory(
        dir.path(),
        super::super::bot_api::TelegramBotApiClient::new("http://127.0.0.1:1"),
        Default::default(),
    )
    .unwrap();
    mgr.complete_deeplink_managed(super::super::manager::TelegramCompleteDeeplinkRequest {
        connection_id: Some("tg-auth".into()),
        chat_id: "12345".into(),
        chat_title: Some("DM".into()),
        bot_id: Some("777".into()),
        bot_username: Some("GoatBot".into()),
        target_bot_id: None,
        linked_external_user_id: Some("u-1".into()),
        linked_goat_account_id: Some("acc-1".into()),
        now_ms: 1_000,
    })
    .unwrap();
    let lease = mgr.leases().acquire("tg-auth", "host-1", 1_000).unwrap();

    let ev = TelegramInboundEvent {
        connection_id: "tg-auth".into(),
        holder_machine_id: "host-1".into(),
        lease_seq: lease.lease_seq,
        update_id: Some(10),
        callback_query_id: Some("cbq-1".into()),
        chat_id: "12345".into(),
        chat_title: None,
        message_thread_id: None,
        is_direct_message: true,
        user_id: "u-1".into(),
        user_display_name: None,
        is_bot: false,
        message_id: "500".into(),
        text: "goat:stop:abcdef".into(),
        requested_runtime_mode: None,
        attachments: Vec::new(),
        active_bot_ids: None,
    };

    // Linked user allowed with FullAccess ceiling.
    assert_eq!(
        mgr.precheck_stop_callback(&ev, Some(InboundOrigin::Managed), 1_010)
            .unwrap(),
        StopPrecheckOutcome::Allowed {
            stop_ceiling: RuntimeMode::FullAccess,
        }
    );

    // Unlink user in Linked auth mode -> denied immediately.
    mgr.unlink_user("tg-auth", "u-1").unwrap();
    assert_eq!(
        mgr.precheck_stop_callback(&ev, Some(InboundOrigin::Managed), 1_020)
            .unwrap(),
        StopPrecheckOutcome::Denied {
            reason: TelegramAuthDenyReason::AccountNotLinked,
        }
    );

    // Switch to Workspace auth mode with FullAccess unlinked ceiling -> capped to Auto.
    mgr.update_routing(super::super::manager::TelegramUpdateRoutingRequest {
        connection_id: "tg-auth".into(),
        auth_mode: Some(ChannelAuthMode::Workspace),
        unlinked_runtime_mode_ceiling: Some(RuntimeMode::FullAccess),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        mgr.precheck_stop_callback(&ev, Some(InboundOrigin::Managed), 1_030)
            .unwrap(),
        StopPrecheckOutcome::Allowed {
            stop_ceiling: RuntimeMode::Auto,
        }
    );
}

#[tokio::test(start_paused = true)]
async fn idle_tick_self_terminates_and_late_status_message_is_deleted() {
    struct DelayedStatusTransport {
        gate: Arc<tokio::sync::Notify>,
        started: Arc<tokio::sync::Notify>,
        deletes: Arc<Mutex<Vec<i64>>>,
    }
    #[async_trait]
    impl TelegramTurnTransport for DelayedStatusTransport {
        async fn send_typing(&self, _: &str, _: &str, _: Option<i64>) -> TypingSendResult {
            TypingSendResult::Sent
        }
        async fn send_stop_status_message(
            &self,
            _: &str,
            _: &str,
            _: Option<i64>,
            _: &str,
            _: InlineKeyboardMarkup,
        ) -> Option<i64> {
            self.started.notify_one();
            self.gate.notified().await;
            Some(901)
        }
        async fn edit_status_message(
            &self,
            _: &str,
            _: &str,
            _: i64,
            _: &str,
            _: InlineKeyboardMarkup,
        ) {
        }
        async fn delete_status_message(&self, _: &str, _: &str, id: i64) {
            self.deletes.lock().unwrap().push(id);
        }
        async fn answer_callback_query(&self, _: &str, _: &str, _: &str, _: Option<&str>, _: bool) {
        }
    }

    let gate = Arc::new(tokio::sync::Notify::new());
    let started = Arc::new(tokio::sync::Notify::new());
    let deletes = Arc::new(Mutex::new(Vec::new()));
    let transport: Arc<dyn TelegramTurnTransport> = Arc::new(DelayedStatusTransport {
        gate: gate.clone(),
        started: started.clone(),
        deletes: deletes.clone(),
    });
    let tracker = Arc::new(TelegramTurnTracker::new(TelegramTurnConfig {
        typing_interval: Duration::from_secs(4),
        stop_button_delay: Duration::ZERO,
        max_typing_duration: Duration::from_secs(60),
        max_active_turns: 16,
    }));

    let _ = tracker
        .start_turn(
            sample_turn("12345", None, "u-1", "thr_race"),
            transport.clone(),
            |_| async { true },
        )
        .unwrap();

    // Wait until send_stop_status_message is in flight, then finish the turn before it returns.
    started.notified().await;
    tracker.finish_thread("thr_race", &transport).await;
    gate.notify_one();
    tokio::task::yield_now().await;
    tokio::task::yield_now().await;
    assert_eq!(*deletes.lock().unwrap(), vec![901]);

    // Also verify self-termination on next typing tick when is_running becomes false.
    let mock = Arc::new(MockTurnTransport::default());
    let running = Arc::new(AtomicBool::new(true));
    let running_cb = running.clone();
    let _ = tracker
        .start_turn(
            sample_turn("12345", None, "u-1", "thr_self_stop"),
            mock.clone(),
            move |_| {
                let r = running_cb.clone();
                async move { r.load(Ordering::SeqCst) }
            },
        )
        .unwrap();
    tokio::time::advance(Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    assert_eq!(mock.status_sends.lock().unwrap().len(), 1);
    running.store(false, Ordering::SeqCst);
    tokio::time::advance(Duration::from_secs(4)).await;
    tokio::task::yield_now().await;
    assert_eq!(tracker.active_count(), 0);
    assert_eq!(*mock.status_deletes.lock().unwrap(), vec![500]);
}
