//! The same calls and the same answers for a personal bot and a one-click connection, against a fake Bot API and a fake
//! bridge.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::http::{StatusCode, Uri};
use axum::{Json, Router};
use goat2_contracts::{ChannelCredentialsInput, SecretPlaintext, ThreadId};

use super::*;
use crate::bridge_client::{BridgeClientConfig, BridgeHttpClient};
use crate::telegram::manager::{TelegramCompleteDeeplinkRequest, TelegramConfigureByobRequest};
use crate::telegram::{StartTelegramTurnRequest, TelegramBotApiClient, TelegramChannelManager};

const CHAT: &str = "12345";
const TOKEN: &str = "123456:CANARY";

/// One scripted answer of Telegram: status, description and retry_after.
type Refusal = (u16, &'static str, Option<u64>);

#[derive(Default)]
struct Telegram {
    calls: Mutex<Vec<(String, Value)>>,
    refusals: Mutex<VecDeque<Refusal>>,
    /// The bridge itself refuses the host.
    bridge_refuses: AtomicBool,
}

impl Telegram {
    fn answer(&self, uri: &Uri, body: Value) -> (StatusCode, Json<Value>) {
        let bridge = uri.path() == "/v1/channels/telegram/send";
        let (method, payload) = if bridge {
            assert_eq!(body["chatId"], CHAT);
            let method = body["method"].as_str().unwrap().to_owned();
            (method, body["payload"].clone())
        } else {
            let method = uri.path().strip_prefix(&format!("/bot{TOKEN}/"));
            (method.expect("bot token path").to_owned(), body)
        };
        if method == "getMe" {
            let me = json!({"id": 777, "is_bot": true, "first_name": "G", "username": "GoatBot"});
            return (StatusCode::OK, Json(json!({"ok": true, "result": me})));
        }
        if bridge && self.bridge_refuses.load(Ordering::SeqCst) {
            let refused = json!({"error": "unauthorized", "message": "entitlement expired"});
            return (StatusCode::UNAUTHORIZED, Json(refused));
        }
        let posted = method == "sendMessage";
        self.calls.lock().unwrap().push((method, payload));
        if let Some((status, detail, wait)) = self.refusals.lock().unwrap().pop_front() {
            let code = StatusCode::from_u16(status).unwrap();
            return (
                code,
                Json(if bridge {
                    json!({"error": "telegram_upstream_error", "upstreamStatus": status,
                           "detail": detail, "retryAfterSecs": wait})
                } else {
                    json!({"ok": false, "error_code": status, "description": detail,
                           "parameters": {"retry_after": wait}})
                }),
            );
        }
        (
            StatusCode::OK,
            Json(match (bridge, posted) {
                (true, true) => json!({"ok": true, "messageId": "500"}),
                (true, false) => json!({"ok": true}),
                (false, true) => json!({"ok": true, "result": {"message_id": 500}}),
                (false, false) => json!({"ok": true, "result": true}),
            }),
        )
    }
}

struct Bed {
    telegram: Arc<Telegram>,
    target: TelegramTarget,
    lease: Arc<AtomicBool>,
    _dir: tempfile::TempDir,
}

impl Bed {
    async fn new(one_click: bool) -> Self {
        let telegram = Arc::new(Telegram::default());
        let server = telegram.clone();
        let app = Router::new().fallback(move |uri: Uri, body: String| {
            let body = serde_json::from_str(&body).unwrap_or(Value::Null);
            let answer = server.answer(&uri, body);
            async move { answer }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });

        let dir = tempfile::tempdir().unwrap();
        let api = TelegramBotApiClient::new(url.clone());
        let manager =
            TelegramChannelManager::open_in_memory(dir.path(), api, Default::default()).unwrap();
        if one_click {
            manager
                .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
                    connection_id: Some("tg".into()),
                    chat_id: CHAT.into(),
                    chat_title: None,
                    bot_id: Some("777".into()),
                    bot_username: Some("GoatBot".into()),
                    target_bot_id: None,
                    linked_external_user_id: Some("u-1".into()),
                    linked_goat_account_id: None,
                    now_ms: 1_000,
                })
                .unwrap();
        } else {
            manager
                .configure_byob(TelegramConfigureByobRequest {
                    connection_id: Some("tg".into()),
                    enabled: true,
                    credentials: Some(ChannelCredentialsInput {
                        bot_token: Some(SecretPlaintext::new(TOKEN)),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .await
                .unwrap();
        }
        let lease = Arc::new(AtomicBool::new(true));
        let held = lease.clone();
        let bridge = BridgeClientConfig::from_base_url(&url).unwrap();
        let hop = Hop {
            telegram: Arc::new(manager),
            bridge: BridgeHttpClient::new(bridge).unwrap(),
            credentials: Arc::new(|| Some(("jwt".into(), "node".into()))),
            telegram_lease: Arc::new(move |_| held.load(Ordering::SeqCst)),
        };
        let turns = Arc::new(TelegramTurnTracker::default());
        let request = StartTelegramTurnRequest {
            connection_id: "tg".into(),
            chat_id: CHAT.into(),
            message_thread_id: Some(42),
            initiator_user_id: "u-1".into(),
            thread_id: ThreadId::new("thr_1"),
        };
        turns.register(1, request);
        let stop = StopButton {
            turns,
            turn: 1,
            token: "tok".into(),
        };
        Self {
            telegram,
            target: TelegramTarget {
                hop,
                connection: "tg".into(),
                chat: CHAT.into(),
                topic: Some(42),
                stop: Some(stop),
            },
            lease,
            _dir: dir,
        }
    }

    fn refuse(&self, refusal: Refusal) {
        self.telegram.refusals.lock().unwrap().push_back(refusal);
    }

    fn calls(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.telegram.calls.lock().unwrap())
    }

    /// Forgets a wait the shared limiter learned.
    fn blocked(&self) -> bool {
        let limiter = self.target.hop.telegram.rate_limiter();
        limiter
            .blocked_until_ms(12345, crate::unified_manager::now_ms())
            .is_some()
    }

    async fn edit(&self) -> Outcome {
        let handle = LiveHandle("500".into());
        self.target
            .edit_or_delete(&handle, LiveChange::Edit("Reading files…".into()))
            .await
    }
}

#[tokio::test]
async fn both_modes_make_the_same_calls() {
    let mut seen = Vec::new();
    for one_click in [false, true] {
        let bed = Bed::new(one_click).await;
        let target = &bed.target;
        assert_eq!(target.send_typing().await, Outcome::Done(()));
        let handle = LiveHandle("500".into());
        assert_eq!(
            target.post_or_stream("Working…").await,
            Outcome::Done(handle.clone())
        );
        assert_eq!(bed.edit().await, Outcome::Done(()));
        for change in [LiveChange::Close("Stopped.".into()), LiveChange::Delete] {
            assert_eq!(
                target.edit_or_delete(&handle, change).await,
                Outcome::Done(())
            );
        }
        seen.push(bed.calls());
    }
    let button = json!({"inline_keyboard": [[{"text": "Stop", "callback_data": "goat:stop:tok"}]]});
    let none = json!({"inline_keyboard": []});
    let expected = [
        ("sendChatAction", json!({"chat_id": CHAT, "message_thread_id": 42, "action": "typing"})),
        (
            "sendMessage",
            json!({"chat_id": CHAT, "message_thread_id": 42, "text": "Working…",
                   "reply_markup": button, "disable_notification": true}),
        ),
        (
            "editMessageText",
            json!({"chat_id": CHAT, "message_id": 500, "text": "Reading files…", "reply_markup": button}),
        ),
        (
            "editMessageText",
            json!({"chat_id": CHAT, "message_id": 500, "text": "Stopped.", "reply_markup": none}),
        ),
        ("deleteMessage", json!({"chat_id": CHAT, "message_id": 500})),
    ]
    .map(|(method, payload)| (method.to_owned(), payload));
    assert_eq!(seen[0], expected);
    assert_eq!(seen[1], expected);
}

#[tokio::test]
async fn both_modes_read_telegrams_refusals_alike() {
    let retry = || Outcome::RetryAfter(RETRY);
    let cases: [(Refusal, Outcome, Outcome<LiveHandle>); 6] = [
        (
            (401, "Unauthorized", None),
            Outcome::AuthRejected,
            Outcome::AuthRejected,
        ),
        (
            (403, "Forbidden: bot was blocked", None),
            Outcome::Refused,
            Outcome::Refused,
        ),
        ((502, "Bad Gateway", None), retry(), Outcome::Ambiguous),
        (
            (400, "Bad Request: message to edit not found", None),
            Outcome::Gone,
            Outcome::Gone,
        ),
        (
            (400, "Bad Request: chat not found", None),
            Outcome::Refused,
            Outcome::Refused,
        ),
        (
            (400, "Bad Request: message is not modified: same", None),
            Outcome::Done(()),
            Outcome::Ambiguous,
        ),
    ];
    for one_click in [false, true] {
        let bed = Bed::new(one_click).await;
        for (refusal, edited, posted) in cases.clone() {
            bed.refuse(refusal);
            assert_eq!(bed.edit().await, edited, "{refusal:?}");
            bed.refuse(refusal);
            assert_eq!(
                bed.target.post_or_stream("Working…").await,
                posted,
                "{refusal:?}"
            );
        }
        assert!(!bed.blocked());
    }
}

/// F3: the wait Telegram asks for holds progress back, and answers learn it from the shared limiter.
#[tokio::test]
async fn a_rate_limit_is_shared_with_the_answers() {
    for one_click in [false, true] {
        let bed = Bed::new(one_click).await;
        bed.refuse((429, "Too Many Requests", Some(17)));
        let wait = Outcome::RetryAfter(Duration::from_secs(17));
        assert_eq!(bed.target.send_typing().await, wait);
        assert!(!bed.blocked(), "a typing limit does not hold answers");
        bed.refuse((429, "Too Many Requests", Some(17)));
        assert_eq!(bed.edit().await, wait);
        assert!(bed.blocked());
        bed.calls();
        assert!(matches!(bed.edit().await, Outcome::RetryAfter(left) if left > RETRY));
        assert!(bed.calls().is_empty());
    }
}

/// F2: trouble on the way to Telegram is not a rejected bot token.
#[tokio::test]
async fn the_way_there_failing_is_not_held_against_the_bot() {
    let bed = Bed::new(true).await;
    bed.telegram.bridge_refuses.store(true, Ordering::SeqCst);
    assert_eq!(bed.target.send_typing().await, Outcome::HopUnavailable);
    for one_click in [false, true] {
        let bed = Bed::new(one_click).await;
        bed.lease.store(false, Ordering::SeqCst);
        assert_eq!(bed.target.send_typing().await, Outcome::HopUnavailable);
        assert!(bed.calls().is_empty(), "no call without the lease");
    }
}

#[tokio::test]
async fn a_shared_bot_writes_less_often() {
    let (own, shared) = (Bed::new(false).await, Bed::new(true).await);
    for chat in [CHAT, "-100777"] {
        let own = own.target.hop.telegram_cadence("tg", chat);
        let shared = shared.target.hop.telegram_cadence("tg", chat);
        assert!(shared.edit > own.edit);
        assert!(own.typing_with_message && !shared.typing_with_message);
    }
}

#[tokio::test]
async fn telegram_typing_keepalive_matches_telegram_window() {
    let bed = Bed::new(false).await;
    assert_eq!(
        bed.target.hop.telegram_cadence("tg", CHAT).typing,
        Duration::from_secs(5)
    );
}
