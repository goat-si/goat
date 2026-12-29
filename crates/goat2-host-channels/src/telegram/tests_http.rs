use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::Path as AxumPath;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use goat2_contracts::{
    ChannelAuthMode, ChannelConnectionMode, ChannelConnectionStatus, ChannelScope, RuntimeMode,
};
use serde_json::{Value, json};
use tokio::sync::watch;

use super::bot_api::{
    KeyboardButtonRequestManagedBot, SendMediaRequest, SendMessageOutcome, SendMessageRequest,
    TelegramApiError, TelegramBotApiClient, TelegramUpdate,
};
use super::config_store::{
    PersistedTelegramConnection, TelegramConfigStore, TelegramOutboxConfig,
    TelegramOutboxEnqueueRequest, TelegramOutboxStatus,
};
use super::manager::TelegramChannelManager;
use super::tests::{byob_request, spawn_mock_telegram};
use super::{redact_telegram_error, telegram_bot_token_secret_name};

#[tokio::test]
async fn configure_byob_verifies_get_me_live_and_redacts_tokens_on_error() {
    let secret_token = "123456789:ABCdefGHIjklMNOpqrSTUvwxYZ_012345";
    let bad_token = "987654321:BADtokenSECRETvalue1234567890";

    let app = Router::new().route(
        "/bot{token}/getMe",
        get(move |AxumPath(tok): AxumPath<String>| async move {
            if tok == secret_token {
                (
                    StatusCode::OK,
                    Json(json!({
                        "ok": true,
                        "result": {
                            "id": 123456789,
                            "is_bot": true,
                            "first_name": "GOAT Bot",
                            "username": "goat_test_bot"
                        }
                    })),
                )
            } else {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({
                        "ok": false,
                        "error_code": 401,
                        "description": format!("Unauthorized token {tok} rejected")
                    })),
                )
            }
        }),
    );
    let base = spawn_mock_telegram(app).await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = TelegramChannelManager::open_in_memory(
        dir.path(),
        TelegramBotApiClient::new(base),
        TelegramOutboxConfig::default(),
    )
    .unwrap();

    let err = mgr
        .configure_byob(byob_request("tg-bad", bad_token))
        .await
        .unwrap_err();
    let err_msg = err.to_string();
    assert!(
        !err_msg.contains(bad_token) && !err_msg.contains("BADtokenSECRET"),
        "token leaked in error: {err_msg}"
    );
    assert!(mgr.get_connection("tg-bad").unwrap().is_none());
    assert!(mgr.load_bot_token("tg-bad").unwrap().is_none());

    let cfg = mgr
        .configure_byob(byob_request("tg-ok", secret_token))
        .await
        .unwrap();
    assert_eq!(cfg.mode, ChannelConnectionMode::Byob);
    assert_eq!(cfg.status, ChannelConnectionStatus::Connected);
    assert_eq!(cfg.bot_handle.as_deref(), Some("goat_test_bot"));
    assert!(cfg.has_bot_token);
    assert!(cfg.attachment_capability.inbound_direct);
    assert!(cfg.attachment_capability.outbound_direct);
    assert_eq!(cfg.attachment_capability.note, None);
    assert!(!serde_json::to_string(&cfg).unwrap().contains(secret_token));

    let redacted = redact_telegram_error(
        "failed calling https://api.telegram.org/bot123456:ABCdefSecret/getMe",
        &[],
    );
    assert!(!redacted.contains("123456:ABCdefSecret"));
}

#[tokio::test]
async fn polling_loop_deletes_webhook_commits_offset_after_ingestion_and_handles_409() {
    let delete_calls = Arc::new(AtomicUsize::new(0));
    let poll_calls = Arc::new(AtomicUsize::new(0));
    let reconnect_calls = Arc::new(AtomicUsize::new(0));
    let seen_offsets = Arc::new(Mutex::new(Vec::<i64>::new()));
    let seen_allowed = Arc::new(Mutex::new(Vec::<Value>::new()));

    let dc = delete_calls.clone();
    let pc = poll_calls.clone();
    let rc = reconnect_calls.clone();
    let so = seen_offsets.clone();
    let sa = seen_allowed.clone();

    let app = Router::new()
        .route(
            "/bot{token}/deleteWebhook",
            post(move || {
                dc.fetch_add(1, Ordering::SeqCst);
                async { Json(json!({ "ok": true, "result": true })) }
            }),
        )
        .route(
            "/bot{token}/getUpdates",
            post(move |Json(body): Json<Value>| {
                let n = pc.fetch_add(1, Ordering::SeqCst);
                so.lock()
                    .unwrap()
                    .push(body["offset"].as_i64().unwrap_or(-1));
                sa.lock().unwrap().push(body["allowed_updates"].clone());
                async move {
                    if n == 0 {
                        (
                            StatusCode::OK,
                            Json(json!({
                                "ok": true,
                                "result": [
                                    {
                                        "update_id": 500,
                                        "message": {
                                            "message_id": 10,
                                            "chat": { "id": 77, "type": "private" },
                                            "text": "first"
                                        }
                                    },
                                    {
                                        "update_id": 501,
                                        "message": {
                                            "message_id": 11,
                                            "chat": { "id": 77, "type": "private" },
                                            "text": "second"
                                        }
                                    }
                                ]
                            })),
                        )
                    } else {
                        (
                            StatusCode::CONFLICT,
                            Json(json!({
                                "ok": false,
                                "error_code": 409,
                                "description": "Conflict: terminated by other getUpdates request"
                            })),
                        )
                    }
                }
            }),
        );
    let client = TelegramBotApiClient::new(spawn_mock_telegram(app).await);
    let store = TelegramConfigStore::open_in_memory().unwrap();
    store
        .upsert_connection(&PersistedTelegramConnection {
            connection_id: "tg-poll".into(),
            mode: ChannelConnectionMode::Byob,
            enabled: true,
            bot_id: Some("1".into()),
            bot_username: Some("bot".into()),
            chat_id: None,
            chat_title: None,
            auth_mode: ChannelAuthMode::Linked,
            unlinked_runtime_mode_ceiling: RuntimeMode::ApprovalRequired,
            channel_scope: ChannelScope::All,
            allowed_scope_ids: vec![],
            bot_bindings: vec![],
            polling_offset: 0,
            last_error: None,
            remote_revoke_warning: None,
        })
        .unwrap();

    let (_tx, rx) = watch::channel(false);
    let ingested = Arc::new(Mutex::new(Vec::<i64>::new()));
    let ing_clone = ingested.clone();
    let res = client
        .run_polling_loop_with_reconnect(
            "123456:ABCdefToken",
            0,
            Some(1),
            rx,
            |upd| {
                let list = ing_clone.clone();
                async move {
                    list.lock().unwrap().push(upd.update_id);
                    Ok::<(), String>(())
                }
            },
            |next_offset| {
                store
                    .commit_polling_offset("tg-poll", next_offset)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
            move || {
                rc.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;

    assert!(matches!(res, Err(TelegramApiError::PollingConflict { .. })));
    assert_eq!(delete_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        reconnect_calls.load(Ordering::SeqCst),
        1,
        "a confirmed polling transport wakes the outbox once"
    );
    assert_eq!(*ingested.lock().unwrap(), vec![500, 501]);
    assert_eq!(*seen_offsets.lock().unwrap(), vec![0, 502]);
    assert_eq!(
        seen_allowed.lock().unwrap()[0],
        json!(["message", "callback_query", "managed_bot"])
    );
    assert_eq!(
        store
            .get_connection("tg-poll")
            .unwrap()
            .unwrap()
            .polling_offset,
        502
    );

    // If ingestion fails on an update, polling_offset MUST NOT advance past that update!
    let committed = Arc::new(Mutex::new(Vec::<i64>::new()));
    let cc = committed.clone();
    let app2 = Router::new()
        .route(
            "/bot{token}/deleteWebhook",
            post(|| async { Json(json!({ "ok": true, "result": true })) }),
        )
        .route(
            "/bot{token}/getUpdates",
            post(|| async { Json(json!({ "ok": true, "result": [{ "update_id": 900 }] })) }),
        );
    let client2 = TelegramBotApiClient::new(spawn_mock_telegram(app2).await);
    let (_tx2, rx2) = watch::channel(false);
    let err = client2
        .run_polling_loop(
            "123456:ABCdefToken",
            0,
            Some(1),
            rx2,
            |_upd| async { Err::<(), String>("disk full".into()) },
            |off| {
                cc.lock().unwrap().push(off);
                Ok::<(), String>(())
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, TelegramApiError::InvalidRequest(_)));
    assert!(committed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn send_message_falls_back_to_plain_text_on_400_and_omits_general_topic_1() {
    let seen_payloads = Arc::new(Mutex::new(Vec::<Value>::new()));
    let sp = seen_payloads.clone();

    let app = Router::new().route(
        "/bot{token}/sendMessage",
        post(move |Json(body): Json<Value>| {
            let mut list = sp.lock().unwrap();
            let attempt = list.len();
            list.push(body);
            async move {
                if attempt == 0 {
                    (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "ok": false,
                            "error_code": 400,
                            "description": "Bad Request: can't parse entities: Unexpected end tag"
                        })),
                    )
                } else {
                    (
                        StatusCode::OK,
                        Json(json!({ "ok": true, "result": { "message_id": 777 } })),
                    )
                }
            }
        }),
    );
    let client = TelegramBotApiClient::new(spawn_mock_telegram(app).await);

    let mut req = SendMessageRequest::html(
        -100123456,
        "<b>broken".into(),
        Some("plain fallback text".into()),
    );
    req.message_thread_id = Some(1);
    req.reply_to_message_id = Some(55);

    let outcome = client.send_message("123456:ABCdefToken", &req).await;
    assert_eq!(
        outcome,
        SendMessageOutcome::Delivered {
            message_id: 777,
            fell_back_to_plain_text: true,
        }
    );

    let payloads = seen_payloads.lock().unwrap();
    assert_eq!(payloads.len(), 2);
    assert_eq!(payloads[0]["parse_mode"], json!("HTML"));
    assert!(payloads[0].get("message_thread_id").is_none());
    assert_eq!(payloads[0]["reply_to_message_id"], json!(55));
    assert!(payloads[1].get("parse_mode").is_none());
    assert_eq!(payloads[1]["text"], json!("plain fallback text"));
    assert!(payloads[1].get("message_thread_id").is_none());
}

#[tokio::test]
async fn outbox_ambiguous_never_auto_retries_on_5xx_or_timeout() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c1 = calls.clone();
    let app = Router::new()
        .route(
            "/bot{token}/getMe",
            get(|| async {
                Json(json!({
                    "ok": true,
                    "result": { "id": 12345, "username": "ambig_bot", "first_name": "Ambig" }
                }))
            }),
        )
        .route(
            "/bot{token}/sendMessage",
            post(move || {
                c1.fetch_add(1, Ordering::SeqCst);
                async {
                    (
                        StatusCode::BAD_GATEWAY,
                        Json(
                            json!({ "ok": false, "error_code": 502, "description": "Bad Gateway" }),
                        ),
                    )
                }
            }),
        );
    let base = spawn_mock_telegram(app).await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = TelegramChannelManager::open_in_memory(
        dir.path(),
        TelegramBotApiClient::with_timeout(base, Duration::from_secs(5)),
        TelegramOutboxConfig::default(),
    )
    .unwrap();
    mgr.configure_byob(byob_request("tg-amb", "12345:ABCdefToken"))
        .await
        .unwrap();
    let lease = mgr.leases().acquire("tg-amb", "mac-1", 1_000).unwrap();

    let enqueued = mgr
        .enqueue_reply(
            TelegramOutboxEnqueueRequest {
                connection_id: "tg-amb".into(),
                idempotency_key: "reply-1".into(),
                lease_seq: lease.lease_seq,
                chat_id: "9001".into(),
                message_thread_id: None,
                reply_to_message_id: None,
                target_external_user_id: Some("9001".into()),
                text: "Hello!".into(),
                parse_mode: Some("HTML".into()),
                max_attempts: None,
            },
            1_000,
        )
        .unwrap();
    assert!(enqueued.created);

    let r1 = mgr
        .flush_outbox("tg-amb", "mac-1", lease.lease_seq, 2_000, 10)
        .await
        .unwrap();
    assert_eq!(r1.claimed, 1);
    assert_eq!(r1.ambiguous, 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let lease2 = mgr.leases().acquire("tg-amb", "mac-1", 60_000).unwrap();
    let r2 = mgr
        .flush_outbox("tg-amb", "mac-1", lease2.lease_seq, 60_000, 10)
        .await
        .unwrap();
    assert_eq!(r2.claimed, 0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        mgr.store().list_outbox("tg-amb").unwrap()[0].status,
        TelegramOutboxStatus::Ambiguous
    );
}

#[tokio::test]
async fn byob_get_file_and_multipart_send_document_work_end_to_end() {
    let seen_ct = Arc::new(Mutex::new(String::new()));
    let ct_clone = seen_ct.clone();
    let app = Router::new()
        .route(
            "/bot{token}/getFile",
            post(|| async {
                Json(json!({
                    "ok": true,
                    "result": {
                        "file_id": "F123",
                        "file_unique_id": "U123",
                        "file_size": 12,
                        "file_path": "documents/file_0.txt"
                    }
                }))
            }),
        )
        .route(
            "/bot{token}/sendDocument",
            post(move |headers: HeaderMap, body: axum::body::Bytes| {
                let ct = headers
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                *ct_clone.lock().unwrap() = ct;
                let text = String::from_utf8_lossy(&body).into_owned();
                assert!(text.contains("name=\"document\"; filename=\"report.txt\""));
                assert!(text.contains("hello bytes"));
                async { Json(json!({ "ok": true, "result": { "message_id": 888 } })) }
            }),
        );
    let base = spawn_mock_telegram(app).await;
    let client = TelegramBotApiClient::new(&base);

    let resolved = client
        .get_file(ChannelConnectionMode::Byob, "12345:USERTOKEN", "F123")
        .await
        .unwrap();
    assert_eq!(
        resolved.download_url,
        format!("{base}/file/bot12345:USERTOKEN/documents/file_0.txt")
    );
    assert!(!format!("{resolved:?}").contains("USERTOKEN"));

    let outcome = client
        .send_document(
            ChannelConnectionMode::Byob,
            "12345:USERTOKEN",
            &SendMediaRequest {
                chat_id: 55,
                message_thread_id: Some(1),
                reply_to_message_id: Some(9),
                caption: Some("Attached"),
                parse_mode: None,
                filename: "report.txt",
                content_type: "text/plain",
                bytes: b"hello bytes",
            },
        )
        .await;
    assert_eq!(
        outcome,
        SendMessageOutcome::Delivered {
            message_id: 888,
            fell_back_to_plain_text: false,
        }
    );
    assert!(
        seen_ct
            .lock()
            .unwrap()
            .starts_with("multipart/form-data; boundary=")
    );
    assert_eq!(
        telegram_bot_token_secret_name("tg-1"),
        "telegram-tg-1-bot-token"
    );
}

#[tokio::test]
async fn managed_bot_api_96_request_token_and_provision_flow() {
    let seen_request_markup = Arc::new(Mutex::new(None::<serde_json::Value>));
    let markup_clone = seen_request_markup.clone();
    let seen_user_id = Arc::new(Mutex::new(None::<i64>));
    let uid_clone = seen_user_id.clone();

    let manager_token = "111111:MANAGER_SECRET_TOKEN_XYZ";
    let child_token = "999999:MANAGED_CHILD_TOKEN_ABC";
    let child_token_resp = child_token.to_owned();

    let app = Router::new()
        .route(
            "/bot{token}/sendMessage",
            post(move |Json(body): Json<serde_json::Value>| {
                let markup_clone = markup_clone.clone();
                async move {
                    *markup_clone.lock().unwrap() = body.get("reply_markup").cloned();
                    Json(json!({ "ok": true, "result": { "message_id": 701 } }))
                }
            }),
        )
        .route(
            "/bot{token}/getManagedBotToken",
            post(move |Json(body): Json<serde_json::Value>| {
                let uid_clone = uid_clone.clone();
                let child_token_resp = child_token_resp.clone();
                async move {
                    let uid = body.get("user_id").and_then(serde_json::Value::as_i64);
                    *uid_clone.lock().unwrap() = uid;
                    if uid == Some(999999) {
                        Json(json!({ "ok": true, "result": child_token_resp }))
                    } else {
                        Json(json!({
                            "ok": false,
                            "error_code": 400,
                            "description": "Bad Request: managed bot not found for token 111111:MANAGER_SECRET_TOKEN_XYZ"
                        }))
                    }
                }
            }),
        )
        .route(
            "/bot{token}/getMe",
            get(|| async {
                Json(json!({
                    "ok": true,
                    "result": {
                        "id": 999999,
                        "username": "my_managed_goat_bot",
                        "first_name": "My Managed GOAT Bot",
                        "can_join_groups": true,
                        "can_read_all_group_messages": true
                    }
                }))
            }),
        );

    let base = spawn_mock_telegram(app).await;
    let client = TelegramBotApiClient::new(&base);

    // 1. Send KeyboardButtonRequestManagedBot reply keyboard
    let req_outcome = client
        .send_managed_bot_request(
            manager_token,
            7001001,
            "Tap below to create a dedicated GOAT bot:",
            "Create GOAT Bot",
            &KeyboardButtonRequestManagedBot {
                request_id: 42,
                suggested_name: Some("My GOAT Bot".into()),
                suggested_username: Some("my_managed_goat_bot".into()),
            },
        )
        .await;
    assert_eq!(
        req_outcome,
        SendMessageOutcome::Delivered {
            message_id: 701,
            fell_back_to_plain_text: false,
        }
    );
    let markup = seen_request_markup.lock().unwrap().clone().unwrap();
    assert_eq!(
        markup["keyboard"][0][0]["request_managed_bot"]["request_id"],
        json!(42)
    );
    assert_eq!(
        markup["keyboard"][0][0]["request_managed_bot"]["suggested_username"],
        json!("my_managed_goat_bot")
    );

    // 2. Deserialize Bot API 9.6 `managed_bot` update & `managed_bot_created` service message
    let update: TelegramUpdate = serde_json::from_value(json!({
        "update_id": 5001,
        "managed_bot": {
            "user": { "id": 551122, "is_bot": false, "first_name": "Jun", "username": "jun" },
            "bot": { "id": 999999, "is_bot": true, "first_name": "My Managed GOAT Bot", "username": "my_managed_goat_bot" }
        },
        "message": {
            "message_id": 702,
            "chat": { "id": 7001001, "type": "private" },
            "date": 1765600000,
            "managed_bot_created": {
                "bot": { "id": 999999, "is_bot": true, "first_name": "My Managed GOAT Bot", "username": "my_managed_goat_bot" }
            }
        }
    }))
    .expect("deserialize Bot API 9.6 managed_bot update");
    assert_eq!(update.managed_bot.as_ref().unwrap().bot.id, 999999);
    assert_eq!(
        update
            .message
            .as_ref()
            .unwrap()
            .managed_bot_created
            .as_ref()
            .unwrap()
            .bot
            .username
            .as_deref(),
        Some("my_managed_goat_bot")
    );

    // 3. Error path redacts manager token
    let err = client
        .get_managed_bot_token(manager_token, 12345)
        .await
        .unwrap_err();
    assert!(!err.to_string().contains("MANAGER_SECRET_TOKEN_XYZ"));

    // 4. End-to-end provision_managed_bot fetches token, verifies getMe, persists independent BYOB conn
    let dir = tempfile::tempdir().unwrap();
    let mgr = TelegramChannelManager::open_in_memory(
        dir.path(),
        TelegramBotApiClient::new(&base),
        TelegramOutboxConfig::default(),
    )
    .unwrap();
    let provisioned = mgr
        .provision_managed_bot(manager_token, 999999, None)
        .await
        .expect("provision managed bot");
    assert_eq!(*seen_user_id.lock().unwrap(), Some(999999));
    assert_eq!(provisioned.mode, ChannelConnectionMode::Byob);
    assert!(provisioned.has_bot_token);
    assert_eq!(
        provisioned.bot_handle.as_deref(),
        Some("my_managed_goat_bot")
    );
    assert!(provisioned.connection_id.starts_with("telegram-"));
}

/// A GOAT link shows its title both as HTML and in the plain text Telegram gets when it refuses the HTML.
#[tokio::test]
async fn an_outbox_reply_shows_a_goat_link_by_its_title_in_html_and_plain_text() {
    let sent = Arc::new(Mutex::new(Vec::<Value>::new()));
    let seen = sent.clone();
    let app = Router::new()
        .route(
            "/bot{token}/getMe",
            get(|| async {
                Json(json!({ "ok": true, "result": { "id": 12345, "username": "b", "first_name": "B" } }))
            }),
        )
        .route(
            "/bot{token}/sendMessage",
            post(move |Json(body): Json<Value>| {
                let html = body.get("parse_mode").is_some();
                seen.lock().unwrap().push(body);
                async move {
                    if html {
                        let refusal = json!({ "ok": false, "error_code": 400, "description": "Bad Request: can't parse entities" });
                        (StatusCode::BAD_REQUEST, Json(refusal))
                    } else {
                        (StatusCode::OK, Json(json!({ "ok": true, "result": { "message_id": 7 } })))
                    }
                }
            }),
        );
    let dir = tempfile::tempdir().unwrap();
    let mgr = TelegramChannelManager::open_in_memory(
        dir.path(),
        TelegramBotApiClient::new(spawn_mock_telegram(app).await),
        TelegramOutboxConfig::default(),
    )
    .unwrap();
    mgr.configure_byob(byob_request("tg-link", "12345:ABCdefToken"))
        .await
        .unwrap();
    let lease = mgr.leases().acquire("tg-link", "mac-1", 1_000).unwrap();
    let reply = TelegramOutboxEnqueueRequest {
        connection_id: "tg-link".into(),
        idempotency_key: "reply-1".into(),
        lease_seq: lease.lease_seq,
        chat_id: "9001".into(),
        message_thread_id: None,
        reply_to_message_id: None,
        target_external_user_id: Some("9001".into()),
        text: "**끝** [빌드](goat-thread://v1/x) [PR](https://x.test/1)".into(),
        parse_mode: Some("HTML".into()),
        max_attempts: None,
    };
    mgr.enqueue_reply(reply, 1_000).unwrap();
    mgr.flush_outbox("tg-link", "mac-1", lease.lease_seq, 2_000, 10)
        .await
        .unwrap();
    let sent = sent.lock().unwrap();
    assert_eq!(
        sent[0]["text"],
        "<b>끝</b> 빌드 <a href=\"https://x.test/1\">PR</a>"
    );
    assert_eq!(sent[1]["text"], "**끝** 빌드 [PR](https://x.test/1)");
}

#[tokio::test]
async fn flush_outbox_claims_one_row_at_a_time_so_mid_batch_stop_keeps_remaining_pending() {
    use tokio::sync::Notify;

    let first_started = Arc::new(Notify::new());
    let release_first = Arc::new(Notify::new());
    let send_calls = Arc::new(AtomicUsize::new(0));
    let fs = first_started.clone();
    let rf = release_first.clone();
    let sc = send_calls.clone();

    let app = Router::new()
        .route(
            "/bot{token}/getMe",
            get(|| async {
                Json(json!({
                    "ok": true,
                    "result": { "id": 12345, "username": "one_row_bot", "first_name": "OneRow" }
                }))
            }),
        )
        .route(
            "/bot{token}/sendMessage",
            post(move |Json(body): Json<Value>| {
                let call = sc.fetch_add(1, Ordering::SeqCst);
                let fs = fs.clone();
                let rf = rf.clone();
                async move {
                    if call == 0 {
                        fs.notify_one();
                        rf.notified().await;
                    }
                    let mid = 100 + call as i64;
                    let _ = body;
                    Json(json!({ "ok": true, "result": { "message_id": mid } }))
                }
            }),
        );

    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(
        TelegramChannelManager::open_in_memory(
            dir.path(),
            TelegramBotApiClient::with_timeout(
                spawn_mock_telegram(app).await,
                Duration::from_secs(5),
            ),
            TelegramOutboxConfig::default(),
        )
        .unwrap(),
    );
    mgr.configure_byob(byob_request("tg-stop", "12345:ABCdefToken"))
        .await
        .unwrap();
    let lease1 = mgr.leases().acquire("tg-stop", "mac-1", 1_000).unwrap();

    for idx in 1..=4 {
        mgr.enqueue_reply(
            TelegramOutboxEnqueueRequest {
                connection_id: "tg-stop".into(),
                idempotency_key: format!("reply-{idx}"),
                lease_seq: lease1.lease_seq,
                chat_id: format!("{}", 9_000 + idx),
                message_thread_id: None,
                reply_to_message_id: None,
                target_external_user_id: Some(format!("{}", 9_000 + idx)),
                text: format!("message {idx}"),
                parse_mode: None,
                max_attempts: None,
            },
            1_000 + idx as u64,
        )
        .unwrap();
    }

    let mgr_task = mgr.clone();
    let handle = tokio::spawn(async move {
        mgr_task
            .flush_outbox("tg-stop", "mac-1", lease1.lease_seq, 2_000, 16)
            .await
    });

    // Wait until reply #1 is mid-send, then abort the worker to simulate stopping mid-batch.
    first_started.notified().await;
    handle.abort();
    let _ = handle.await;
    release_first.notify_waiters();

    // Recovery under a new lease settles stale in-flight rows to ambiguous.
    let lease2 = mgr.leases().acquire("tg-stop", "mac-2", 60_000).unwrap();
    let settled = mgr
        .store()
        .mark_stale_in_flight_ambiguous("tg-stop", lease2.lease_seq, 60_000)
        .unwrap();
    assert_eq!(
        settled, 1,
        "only the single row mid-send may become ambiguous; unsent rows must stay pending"
    );

    let rows = mgr.store().list_outbox("tg-stop").unwrap();
    assert_eq!(rows[0].status, TelegramOutboxStatus::Ambiguous);
    for row in &rows[1..] {
        assert_eq!(
            row.status,
            TelegramOutboxStatus::Pending,
            "unsent row {} must remain retryable",
            row.idempotency_key
        );
        assert_eq!(row.attempts, 0);
    }

    // Remaining 3 replies deliver cleanly on the next flush under lease2.
    let report = mgr
        .flush_outbox("tg-stop", "mac-2", lease2.lease_seq, 60_000, 16)
        .await
        .unwrap();
    assert_eq!(report.claimed, 3);
    assert_eq!(report.delivered, 3);
    assert_eq!(report.ambiguous, 0);
}

#[tokio::test]
async fn flush_outbox_stops_before_claiming_next_row_when_lease_is_lost_mid_batch() {
    use tokio::sync::Notify;

    let first_started = Arc::new(Notify::new());
    let release_first = Arc::new(Notify::new());
    let send_calls = Arc::new(AtomicUsize::new(0));
    let fs = first_started.clone();
    let rf = release_first.clone();
    let sc = send_calls.clone();

    let app = Router::new()
        .route(
            "/bot{token}/getMe",
            get(|| async {
                Json(json!({
                    "ok": true,
                    "result": { "id": 12345, "username": "lease_loss_bot", "first_name": "LeaseLoss" }
                }))
            }),
        )
        .route(
            "/bot{token}/sendMessage",
            post(move || {
                let call = sc.fetch_add(1, Ordering::SeqCst);
                let fs = fs.clone();
                let rf = rf.clone();
                async move {
                    if call == 0 {
                        fs.notify_one();
                        rf.notified().await;
                    }
                    Json(json!({ "ok": true, "result": { "message_id": 200 + call as i64 } }))
                }
            }),
        );

    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(
        TelegramChannelManager::open_in_memory(
            dir.path(),
            TelegramBotApiClient::with_timeout(
                spawn_mock_telegram(app).await,
                Duration::from_secs(5),
            ),
            TelegramOutboxConfig::default(),
        )
        .unwrap(),
    );
    mgr.configure_byob(byob_request("tg-lease", "12345:ABCdefToken"))
        .await
        .unwrap();
    let lease1 = mgr.leases().acquire("tg-lease", "mac-1", 1_000).unwrap();

    for idx in 1..=3 {
        mgr.enqueue_reply(
            TelegramOutboxEnqueueRequest {
                connection_id: "tg-lease".into(),
                idempotency_key: format!("reply-{idx}"),
                lease_seq: lease1.lease_seq,
                chat_id: format!("{}", 9_100 + idx),
                message_thread_id: None,
                reply_to_message_id: None,
                target_external_user_id: Some(format!("{}", 9_100 + idx)),
                text: format!("msg {idx}"),
                parse_mode: None,
                max_attempts: None,
            },
            1_000 + idx as u64,
        )
        .unwrap();
    }

    let mgr_task = mgr.clone();
    let handle = tokio::spawn(async move {
        mgr_task
            .flush_outbox("tg-lease", "mac-1", lease1.lease_seq, 2_000, 16)
            .await
    });

    first_started.notified().await;
    // Another host takes over the lease while reply #1 is mid-send.
    let lease2 = mgr.leases().acquire("tg-lease", "mac-2", 60_000).unwrap();
    release_first.notify_one();

    let flush_res = handle.await.unwrap();
    assert!(
        flush_res.is_err(),
        "stale lease must stop batch before claiming row #2: {flush_res:?}"
    );
    assert_eq!(send_calls.load(Ordering::SeqCst), 1);

    // Rows #2 and #3 were never claimed and remain pending for lease2.
    let rows = mgr.store().list_outbox("tg-lease").unwrap();
    assert_eq!(rows[0].status, TelegramOutboxStatus::Delivered);
    assert_eq!(rows[1].status, TelegramOutboxStatus::Pending);
    assert_eq!(rows[2].status, TelegramOutboxStatus::Pending);

    let r2 = mgr
        .flush_outbox("tg-lease", "mac-2", lease2.lease_seq, 60_000, 16)
        .await
        .unwrap();
    assert_eq!(r2.claimed, 2);
    assert_eq!(r2.delivered, 2);
}

#[tokio::test]
async fn flush_outbox_with_clock_stops_when_lease_expires_mid_batch() {
    use std::sync::atomic::AtomicU64;

    let clock_ms = Arc::new(AtomicU64::new(2_000));
    let send_calls = Arc::new(AtomicUsize::new(0));
    let clk_srv = clock_ms.clone();
    let sc = send_calls.clone();

    let app =
        Router::new()
            .route(
                "/bot{token}/getMe",
                get(|| async {
                    Json(json!({
                        "ok": true,
                        "result": { "id": 12345, "username": "exp_bot", "first_name": "Exp" }
                    }))
                }),
            )
            .route(
                "/bot{token}/sendMessage",
                post(move || {
                    let call = sc.fetch_add(1, Ordering::SeqCst);
                    // Advance clock past lease expiry during the first HTTP send.
                    if call == 0 {
                        clk_srv.store(120_000, Ordering::SeqCst);
                    }
                    async move {
                        Json(json!({ "ok": true, "result": { "message_id": 300 + call as i64 } }))
                    }
                }),
            );

    let dir = tempfile::tempdir().unwrap();
    let mgr = TelegramChannelManager::open_in_memory(
        dir.path(),
        TelegramBotApiClient::with_timeout(spawn_mock_telegram(app).await, Duration::from_secs(5)),
        TelegramOutboxConfig::default(),
    )
    .unwrap();
    mgr.configure_byob(byob_request("tg-exp", "12345:ABCdefToken"))
        .await
        .unwrap();
    let lease1 = mgr.leases().acquire("tg-exp", "mac-1", 1_000).unwrap();

    for idx in 1..=3 {
        mgr.enqueue_reply(
            TelegramOutboxEnqueueRequest {
                connection_id: "tg-exp".into(),
                idempotency_key: format!("reply-{idx}"),
                lease_seq: lease1.lease_seq,
                chat_id: format!("{}", 9_200 + idx),
                message_thread_id: None,
                reply_to_message_id: None,
                target_external_user_id: Some(format!("{}", 9_200 + idx)),
                text: format!("msg {idx}"),
                parse_mode: None,
                max_attempts: None,
            },
            1_000 + idx as u64,
        )
        .unwrap();
    }

    let clk_ref = clock_ms.clone();
    let res = mgr
        .flush_outbox_with_clock("tg-exp", "mac-1", lease1.lease_seq, 16, || {
            clk_ref.load(Ordering::SeqCst)
        })
        .await;
    assert!(
        res.is_err(),
        "expired lease must stop batch before claiming row #2: {res:?}"
    );
    assert_eq!(send_calls.load(Ordering::SeqCst), 1);

    let rows = mgr.store().list_outbox("tg-exp").unwrap();
    assert_eq!(rows[0].status, TelegramOutboxStatus::Delivered);
    assert_eq!(rows[1].status, TelegramOutboxStatus::Pending);
    assert_eq!(rows[2].status, TelegramOutboxStatus::Pending);
}
