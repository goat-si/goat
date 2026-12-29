//! Unit and mock Axum HTTP/WebSocket tests for Discord formatting, rate limiting, REST v10,
//! and Gateway v10 state machine + loop.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message as WsMessage, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::*;

#[test]
fn message_update_refreshes_cached_quote_reference() {
    let frame = parse_gateway_frame(
        r#"{"op":0,"t":"MESSAGE_UPDATE","s":9,"d":{"id":"quoted-1","content":"edited quote"}}"#,
    )
    .unwrap();
    assert!(matches!(
        frame,
        GatewayFrame::Dispatch {
            event,
            ..
        } if matches!(*event, GatewayDispatch::MessageUpdate { .. })
    ));
}

#[test]
fn a_message_update_is_used_by_the_next_quoted_message() {
    let mut state = GatewaySessionState::default();
    let token = SecretToken::new("token".into());
    let create = |content: &str| GatewayFrame::Dispatch {
        seq: Some(1),
        event: Box::new(GatewayDispatch::MessageCreate(DiscordGatewayMessage {
            message_id: "reply-1".into(),
            guild_id: Some("guild-1".into()),
            guild_name: None,
            channel_id: "channel-1".into(),
            channel_name: None,
            thread_id: None,
            author_id: "person-1".into(),
            author_username: "person".into(),
            author_is_bot: false,
            content: "answer".into(),
            attachments: Vec::new(),
            referenced_message_id: Some("quoted-1".into()),
            quoted_reference: (content != "missing").then(|| DiscordQuotedReference {
                message_id: "quoted-1".into(),
                content: content.into(),
                author_username: "author".into(),
                author_is_bot: false,
            }),
        })),
    };
    let GatewayAction::InboundMessage(first) =
        state.on_frame(create("before edit"), &token, DISCORD_DEFAULT_INTENTS, 0.5)
    else {
        panic!("expected first message");
    };
    assert_eq!(
        first.quoted_reference.as_ref().unwrap().content,
        "before edit"
    );
    let update = parse_gateway_frame(
        r#"{"op":0,"t":"MESSAGE_UPDATE","s":2,"d":{"id":"quoted-1","content":"after edit"}}"#,
    )
    .unwrap();
    assert_eq!(
        state.on_frame(update, &token, DISCORD_DEFAULT_INTENTS, 0.5),
        GatewayAction::None
    );
    let GatewayAction::InboundMessage(next) =
        state.on_frame(create("missing"), &token, DISCORD_DEFAULT_INTENTS, 0.5)
    else {
        panic!("expected cached quoted message");
    };
    assert_eq!(
        next.quoted_reference.as_ref().unwrap().content,
        "after edit"
    );
}

#[test]
fn quote_cache_is_bounded_and_ignores_unknown_updates() {
    let mut state = GatewaySessionState::default();
    let token = SecretToken::new("token".into());
    for index in 0..300 {
        let message_id = format!("quoted-{index}");
        let frame = GatewayFrame::Dispatch {
            seq: Some(index),
            event: Box::new(GatewayDispatch::MessageCreate(DiscordGatewayMessage {
                message_id: format!("reply-{index}"),
                guild_id: None,
                guild_name: None,
                channel_id: "channel-1".into(),
                channel_name: None,
                thread_id: None,
                author_id: "person-1".into(),
                author_username: "person".into(),
                author_is_bot: false,
                content: "answer".into(),
                attachments: Vec::new(),
                referenced_message_id: Some(message_id.clone()),
                quoted_reference: Some(DiscordQuotedReference {
                    message_id,
                    content: "quote".into(),
                    author_username: "author".into(),
                    author_is_bot: false,
                }),
            })),
        };
        let _ = state.on_frame(frame, &token, DISCORD_DEFAULT_INTENTS, 0.5);
    }
    assert_eq!(state.quote_cache_len(), 256);
    let update = parse_gateway_frame(
        r#"{"op":0,"t":"MESSAGE_UPDATE","s":301,"d":{"id":"unknown","content":"ignored"}}"#,
    )
    .unwrap();
    assert_eq!(
        state.on_frame(update, &token, DISCORD_DEFAULT_INTENTS, 0.5),
        GatewayAction::None
    );
    assert_eq!(state.quote_cache_len(), 256);
}

pub(super) async fn spawn_axum(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[test]
fn chunker_respects_2000_codepoints_with_cjk_emoji_and_reopens_fences() {
    let mut body = String::from("```rust\n");
    for i in 0..160 {
        body.push_str(&format!("let msg_{i} = \"안녕하세요 🚀 테스트 라인\";\n"));
    }
    body.push_str("```\nDone.");

    let chunks = chunk_discord_message(&body, DISCORD_MAX_MESSAGE_CHARS);
    assert!(chunks.len() >= 2, "expected multiple chunks");
    for (idx, chunk) in chunks.iter().enumerate() {
        let count = chunk.chars().count();
        assert!(
            count <= DISCORD_MAX_MESSAGE_CHARS,
            "chunk {idx} exceeded 2000 code points: {count}"
        );
    }
    assert!(
        chunks[0].trim_end().ends_with("```"),
        "chunk 0 must close open rust fence"
    );
    assert!(
        chunks[1].starts_with("```rust\n"),
        "chunk 1 must reopen rust fence with language tag"
    );
}

#[test]
fn cjk_markdown_table_converts_to_bullets_and_preserves_fenced_code() {
    let md = "\
| 항목 | 상태 | 담당 |
| --- | :---: | ---: |
| API 연동 | 완료 | 준 |
| 게이트웨이 | 진행중 | 팀 |

```markdown
| kept | inside | fence |
| --- | --- | --- |
| a | b | c |
```

| 키 | 값 |
| --- | --- |
| 포트 | 443 |";

    let converted = convert_markdown_tables_to_bullets(md);
    assert!(converted.contains("- **API 연동** — 상태: 완료, 담당: 준"));
    assert!(converted.contains("- **게이트웨이** — 상태: 진행중, 담당: 팀"));
    assert!(converted.contains("- **포트**: 443"));
    assert!(
        converted.contains("| kept | inside | fence |"),
        "fenced code table must remain verbatim"
    );
}

#[test]
fn mention_sanitization_neutralizes_everyone_here_and_role_pings() {
    let raw = "Alert @everyone and @HERE and <@&123456789012345678> now!";
    let safe = sanitize_discord_mentions(raw);
    assert!(!safe.contains("@everyone"));
    assert!(!safe.contains("@here"));
    assert!(!safe.contains("@HERE"));
    assert!(!safe.contains("<@&123456789012345678>"));
    assert!(safe.contains("@\u{200B}everyone"));
    assert!(safe.contains("@\u{200B}HERE"));
    assert!(safe.contains("<@\u{200B}&123456789012345678>"));
    assert_eq!(allowed_mentions_none(), json!({ "parse": [] }));
}

#[test]
fn rate_limiter_tracks_buckets_global_50_rps_and_429_retry_after() {
    let limiter = DiscordRateLimiter::new();
    let t0 = Instant::now();

    let mut headers = HeaderMap::new();
    headers.insert("x-ratelimit-bucket", "abc123".parse().unwrap());
    headers.insert("x-ratelimit-limit", "5".parse().unwrap());
    headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
    headers.insert("x-ratelimit-reset-after", "1.500".parse().unwrap());
    let parsed = DiscordRateLimitHeaders::from_headers(&headers);
    limiter.update_parsed_at("POST /channels/chan-1/messages", &parsed, t0);

    let wait = limiter.try_acquire_at("POST /channels/chan-1/messages", t0);
    assert!(wait >= Duration::from_millis(1_490));
    assert_eq!(
        limiter.try_acquire_at("POST /channels/chan-2/messages", t0),
        Duration::ZERO
    );
    let t1 = t0 + Duration::from_millis(1_550);
    assert_eq!(
        limiter.try_acquire_at("POST /channels/chan-1/messages", t1),
        Duration::ZERO
    );

    limiter.record_429_at("POST /channels/chan-9/messages", &parsed, 2_500, false, t1);
    let wait_429 = limiter.try_acquire_at("POST /channels/chan-9/messages", t1);
    assert!(wait_429 >= Duration::from_millis(2_490));
    assert_eq!(limiter.stats().total_429s, 1);

    let global_limiter = DiscordRateLimiter::new();
    let tg = Instant::now();
    for _ in 0..DISCORD_GLOBAL_RPS {
        assert_eq!(
            global_limiter.try_acquire_at("GET /users/@me", tg),
            Duration::ZERO
        );
    }
    let global_wait = global_limiter.try_acquire_at("GET /users/@me", tg);
    assert!(global_wait > Duration::ZERO && global_wait <= Duration::from_secs(1));
}

#[tokio::test]
async fn rest_client_sends_allowed_mentions_multipart_webhook_and_classifies_outcomes() {
    let captured_msg = Arc::new(Mutex::new(None::<Value>));
    let captured_webhook_auth = Arc::new(Mutex::new(None::<String>));
    let captured_multipart = Arc::new(Mutex::new(None::<(String, Vec<u8>)>));

    let cap_msg = captured_msg.clone();
    let cap_mp = captured_multipart.clone();
    let cap_wh = captured_webhook_auth.clone();

    let app = Router::new()
        .route(
            "/channels/{id}/messages",
            post(move |axum::extract::Path(id): axum::extract::Path<String>, headers: HeaderMap, body: Bytes| {
                let cap_msg = cap_msg.clone();
                let cap_mp = cap_mp.clone();
                async move {
                    let ct = headers
                        .get("content-type")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_owned();
                    if ct.starts_with("multipart/form-data") {
                        *cap_mp.lock().unwrap() = Some((ct, body.to_vec()));
                        return (StatusCode::OK, axum::Json(json!({ "id": "msg-file-1" }))).into_response();
                    }
                    if id == "chan-429" {
                        return Response::builder()
                            .status(StatusCode::TOO_MANY_REQUESTS)
                            .header("x-ratelimit-bucket", "b-429")
                            .body(axum::body::Body::from(r#"{"message":"You are being rate limited.","retry_after":1.25,"global":false}"#))
                            .unwrap();
                    }
                    if id == "chan-502" {
                        return (StatusCode::BAD_GATEWAY, "upstream timeout").into_response();
                    }
                    if id == "chan-403" {
                        return (
                            StatusCode::FORBIDDEN,
                            axum::Json(json!({ "code": 50013, "message": "Missing Permissions" })),
                        )
                            .into_response();
                    }
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    *cap_msg.lock().unwrap() = Some(parsed);
                    (StatusCode::OK, axum::Json(json!({ "id": "msg-ok-1" }))).into_response()
                }
            }),
        )
        .route(
            "/webhooks/{app_id}/{token}",
            post(move |headers: HeaderMap, _body: Bytes| {
                let cap_wh = cap_wh.clone();
                async move {
                    *cap_wh.lock().unwrap() = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    (StatusCode::OK, axum::Json(json!({ "id": "wh-file-1" }))).into_response()
                }
            }),
        )
        .route(
            "/guilds/{gid}/channels",
            get(|| async {
                axum::Json(json!([
                    { "id": "c1", "name": "general", "type": 0, "position": 1 },
                    { "id": "c2", "name": "voice-chat", "type": 2, "position": 2 },
                    { "id": "c3", "name": "announcements", "type": 5, "position": 0 }
                ]))
            }),
        )
        .route("/channels/{id}/typing", post(|| async { StatusCode::NO_CONTENT }))
        .route(
            "/channels/{id}/messages/{mid}/reactions/{emoji}/@me",
            put(|| async { StatusCode::NO_CONTENT }).delete(|| async { StatusCode::NO_CONTENT }),
        );

    let base = spawn_axum(app).await;
    let client = DiscordRestClient::with_base_url(base).unwrap();
    let token = SecretToken::new("test-bot-token".into());

    let ok = client
        .send_message(
            &token,
            &DiscordSendMessageRequest {
                channel_id: "chan-1".into(),
                content: "hello".into(),
                reply_to_message_id: Some("orig-1".into()),
                components: None,
            },
        )
        .await;
    assert_eq!(
        ok,
        SendOutcome::Delivered {
            message_id: "msg-ok-1".into()
        }
    );
    let sent = captured_msg.lock().unwrap().clone().unwrap();
    assert_eq!(sent["allowed_mentions"], json!({ "parse": [] }));
    assert_eq!(sent["message_reference"]["message_id"], json!("orig-1"));

    let r429 = client
        .send_message(
            &token,
            &DiscordSendMessageRequest {
                channel_id: "chan-429".into(),
                content: "hi".into(),
                reply_to_message_id: None,
                components: None,
            },
        )
        .await;
    assert!(matches!(
        r429,
        SendOutcome::Retryable {
            retry_after_ms: 1250,
            ..
        }
    ));

    let r502 = client
        .send_message(
            &token,
            &DiscordSendMessageRequest {
                channel_id: "chan-502".into(),
                content: "hi".into(),
                reply_to_message_id: None,
                components: None,
            },
        )
        .await;
    assert!(matches!(r502, SendOutcome::Ambiguous { .. }));

    let r403 = client
        .send_message(
            &token,
            &DiscordSendMessageRequest {
                channel_id: "chan-403".into(),
                content: "hi".into(),
                reply_to_message_id: None,
                components: None,
            },
        )
        .await;
    assert!(matches!(
        r403,
        SendOutcome::Permanent {
            status: 403,
            code: Some(50013),
            ..
        }
    ));

    let file = DiscordOutboundFile {
        filename: "report.txt".into(),
        content_type: "text/plain".into(),
        bytes: b"hello attachment".to_vec(),
    };
    let f_out = client
        .send_message_with_file(&token, "chan-1", Some("See file"), None, &file)
        .await;
    assert_eq!(
        f_out,
        SendOutcome::Delivered {
            message_id: "msg-file-1".into()
        }
    );
    let (mp_ct, mp_bytes) = captured_multipart.lock().unwrap().clone().unwrap();
    assert!(mp_ct.starts_with("multipart/form-data; boundary="));
    let mp_str = String::from_utf8_lossy(&mp_bytes);
    assert!(mp_str.contains("payload_json"));
    assert!(mp_str.contains("files[0]"));
    assert!(mp_str.contains("hello attachment"));

    let wh_out = client
        .send_interaction_followup_with_file("app-123", "inter-tok-xyz", Some("Result"), &file)
        .await;
    assert_eq!(
        wh_out,
        SendOutcome::Delivered {
            message_id: "wh-file-1".into()
        }
    );
    assert_eq!(captured_webhook_auth.lock().unwrap().clone(), None);

    let scopes = client.list_guild_channels(&token, "guild-1").await.unwrap();
    assert_eq!(scopes.len(), 2);
    assert_eq!(scopes[0].id, "c3");
    assert_eq!(scopes[1].id, "c1");
    client.trigger_typing(&token, "chan-1").await.unwrap();
    client
        .add_reaction(&token, "chan-1", "m1", REACTION_THINKING)
        .await
        .unwrap();
    client
        .remove_own_reaction(&token, "chan-1", "m1", REACTION_THINKING)
        .await
        .unwrap();

    let invite = build_byob_invite_url("123456789");
    assert!(invite.contains("client_id=123456789"));
    assert!(invite.contains(&format!("permissions={DISCORD_BYOB_PERMISSIONS}")));
}

#[test]
fn gateway_state_machine_drops_self_echo_and_builds_resume_payload() {
    let token = SecretToken::new("gw-secret-token".into());
    let mut state = GatewaySessionState::new(None);

    let hello = parse_gateway_frame(r#"{"op":10,"d":{"heartbeat_interval":41250}}"#).unwrap();
    match state.on_frame(hello, &token, DISCORD_DEFAULT_INTENTS, 0.5) {
        GatewayAction::SendAndScheduleHeartbeat {
            payload,
            first_heartbeat_ms,
            interval_ms,
        } => {
            assert_eq!(payload["op"], json!(2));
            assert_eq!(payload["d"]["intents"], json!(DISCORD_DEFAULT_INTENTS));
            assert_eq!(interval_ms, 41_250);
            assert!(first_heartbeat_ms > 0 && first_heartbeat_ms <= 41_250);
        }
        other => panic!("expected Identify action, got {other:?}"),
    }

    let ready = parse_gateway_frame(
        r#"{"op":0,"s":1,"t":"READY","d":{"session_id":"sess-99","resume_gateway_url":"wss://resume.discord.gg","user":{"id":"bot-7","username":"goat"}}}"#,
    )
    .unwrap();
    assert!(matches!(
        state.on_frame(ready, &token, DISCORD_DEFAULT_INTENTS, 0.2),
        GatewayAction::Ready { ref session_id, ref bot_user_id, .. }
            if session_id == "sess-99" && bot_user_id == "bot-7"
    ));

    let self_msg = parse_gateway_frame(
        r#"{"op":0,"s":2,"t":"MESSAGE_CREATE","d":{"id":"m1","channel_id":"c1","content":"echo","author":{"id":"bot-7","username":"goat","bot":false}}}"#,
    )
    .unwrap();
    assert_eq!(
        state.on_frame(self_msg, &token, DISCORD_DEFAULT_INTENTS, 0.2),
        GatewayAction::DroppedSelfEcho
    );

    let bot_msg = parse_gateway_frame(
        r#"{"op":0,"s":3,"t":"MESSAGE_CREATE","d":{"id":"m2","channel_id":"c1","content":"bot","author":{"id":"other-bot","username":"other","bot":true}}}"#,
    )
    .unwrap();
    assert_eq!(
        state.on_frame(bot_msg, &token, DISCORD_DEFAULT_INTENTS, 0.2),
        GatewayAction::DroppedSelfEcho
    );

    let frame = json!({"op":0,"s":3,"t":"MESSAGE_CREATE","d":{
        "id":"m-bot","type":0,"guild_id":"g1","channel_id":"c1","content":"<@bot-7> status?",
        "mentions":[{"id":"bot-7"}],"author":{"id":"other","bot":true}
    }});
    assert!(matches!(
        state.on_frame(
            parse_gateway_frame(&frame.to_string()).unwrap(),
            &token,
            DISCORD_DEFAULT_INTENTS,
            0.2
        ),
        GatewayAction::InboundMessage(_)
    ));
    for (field, value) in [
        ("webhook_id", json!("w")),
        ("mentions", json!([])),
        ("type", json!(19)),
    ] {
        let mut invalid = frame.clone();
        invalid["d"][field] = value;
        assert_eq!(
            state.on_frame(
                parse_gateway_frame(&invalid.to_string()).unwrap(),
                &token,
                DISCORD_DEFAULT_INTENTS,
                0.2
            ),
            GatewayAction::DroppedSelfEcho
        );
    }

    let human_msg = parse_gateway_frame(
        r#"{"op":0,"s":4,"t":"MESSAGE_CREATE","d":{"id":"m3","guild_id":"g1","channel_id":"c1","content":"hi","author":{"id":"u1","username":"alice","bot":false}}}"#,
    )
    .unwrap();
    assert!(matches!(
        state.on_frame(human_msg, &token, DISCORD_DEFAULT_INTENTS, 0.2),
        GatewayAction::InboundMessage(ref m) if m.message_id == "m3" && m.author_id == "u1"
    ));

    assert_eq!(
        state.on_frame(
            GatewayFrame::Reconnect,
            &token,
            DISCORD_DEFAULT_INTENTS,
            0.2
        ),
        GatewayAction::Reconnect { resume: true }
    );
    let hello2 = parse_gateway_frame(r#"{"op":10,"d":{"heartbeat_interval":41250}}"#).unwrap();
    match state.on_frame(hello2, &token, DISCORD_DEFAULT_INTENTS, 0.2) {
        GatewayAction::SendAndScheduleHeartbeat { payload, .. } => {
            assert_eq!(payload["op"], json!(6));
            assert_eq!(payload["d"]["session_id"], json!("sess-99"));
            assert_eq!(payload["d"]["seq"], json!(4));
        }
        other => panic!("expected Resume payload, got {other:?}"),
    }

    assert_eq!(
        state.on_frame(
            GatewayFrame::InvalidSession { resumable: false },
            &token,
            DISCORD_DEFAULT_INTENTS,
            0.2
        ),
        GatewayAction::Reconnect { resume: false }
    );
    assert!(state.session_id.is_none());
}

#[tokio::test]
async fn gateway_loop_connects_identifies_and_filters_self_echo_over_websocket() {
    let app = Router::new().route(
        "/",
        get(|ws: WebSocketUpgrade| async move {
            ws.on_upgrade(|mut socket| async move {
                let _ = socket
                    .send(WsMessage::Text(r#"{"op":10,"d":{"heartbeat_interval":30000}}"#.into()))
                    .await;
                if let Some(Ok(WsMessage::Text(identify))) = socket.recv().await {
                    let parsed: Value = serde_json::from_str(&identify).unwrap();
                    assert_eq!(parsed["op"], json!(2));
                }
                let _ = socket
                    .send(WsMessage::Text(
                        r#"{"op":0,"s":1,"t":"READY","d":{"session_id":"s-ws","resume_gateway_url":"","user":{"id":"bot-ws","username":"goat"}}}"#.into(),
                    ))
                    .await;
                let _ = socket
                    .send(WsMessage::Text(
                        r#"{"op":0,"s":2,"t":"MESSAGE_CREATE","d":{"id":"m-self","channel_id":"c1","content":"me","author":{"id":"bot-ws","username":"goat","bot":true}}}"#.into(),
                    ))
                    .await;
                let _ = socket
                    .send(WsMessage::Text(
                        r#"{"op":0,"s":3,"t":"MESSAGE_CREATE","d":{"id":"m-real","channel_id":"c1","content":"ping","author":{"id":"u-real","username":"jun","bot":false}}}"#.into(),
                    ))
                    .await;
                let _ = socket.recv().await;
            })
        }),
    );

    let base_http = spawn_axum(app).await;
    let ws_url = base_http.replacen("http://", "ws://", 1);
    let (tx, mut rx) = mpsc::channel(16);
    let (stop_tx, stop_rx) = watch::channel(false);

    let handle = tokio::spawn(run_gateway_loop(
        ws_url,
        SecretToken::new("tok".into()),
        DISCORD_DEFAULT_INTENTS,
        None,
        tx,
        stop_rx,
    ));

    let ev1 = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(ev1, GatewayLoopEvent::Ready { ref session_id, .. } if session_id == "s-ws"));

    let ev2 = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(ev2, GatewayLoopEvent::InboundMessage(ref m) if m.message_id == "m-real"));

    let _ = stop_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(5), handle).await;
}

#[tokio::test]
async fn gateway_parses_recursive_interaction_options_and_rest_interaction_webhooks_omit_bot_header()
 {
    let raw = json!({
        "op": 0,
        "s": 7,
        "t": "INTERACTION_CREATE",
        "d": {
            "id": "int-99",
            "application_id": "app-77",
            "token": "tok-inter-0123456789",
            "type": 2,
            "channel": { "id": "dm-ch-9" },
            "user": { "id": "u-1", "username": "jun" },
            "data": {
                "name": "link",
                "options": [
                    { "type": 3, "name": "code", "value": "CODE12345678" }
                ],
                "resolved": {
                    "attachments": {
                        "att-1": {
                            "id": "att-1",
                            "filename": "notes.txt",
                            "url": "https://cdn.discordapp.com/attachments/1/2/notes.txt",
                            "content_type": "text/plain",
                            "size": 12
                        }
                    }
                }
            }
        }
    })
    .to_string();
    let frame = parse_gateway_frame(&raw).unwrap();
    let GatewayFrame::Dispatch { event, .. } = frame else {
        panic!("expected dispatch frame");
    };
    let GatewayDispatch::InteractionCreate(inter) = *event else {
        panic!("expected InteractionCreate");
    };
    assert_eq!(inter.channel_id.as_deref(), Some("dm-ch-9"));
    assert_eq!(inter.text.as_deref(), Some("/link CODE12345678"));
    assert_eq!(inter.attachments.len(), 1);
    assert_eq!(inter.attachments[0].filename, "notes.txt");

    let seen_auth = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let s1 = seen_auth.clone();
    let s2 = seen_auth.clone();
    let s3 = seen_auth.clone();
    let app = Router::new()
        .route(
            "/interactions/{id}/{tok}/callback",
            post(move |headers: axum::http::HeaderMap| {
                let s = s1.clone();
                async move {
                    s.lock().unwrap().push(
                        headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned),
                    );
                    StatusCode::NO_CONTENT
                }
            }),
        )
        .route(
            "/webhooks/{app}/{tok}/messages/@original",
            axum::routing::patch(move |headers: axum::http::HeaderMap| {
                let s = s2.clone();
                async move {
                    s.lock().unwrap().push(
                        headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned),
                    );
                    (StatusCode::OK, axum::Json(json!({ "id": "orig-1" })))
                }
            }),
        )
        .route(
            "/webhooks/{app}/{tok}",
            post(move |headers: axum::http::HeaderMap| {
                let s = s3.clone();
                async move {
                    s.lock().unwrap().push(
                        headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned),
                    );
                    (StatusCode::OK, axum::Json(json!({ "id": "follow-1" })))
                }
            }),
        );

    let base = spawn_axum(app).await;
    let client = DiscordRestClient::with_base_url(base).unwrap();
    client
        .ack_interaction_deferred("int-99", "tok-inter-0123456789", true)
        .await
        .unwrap();
    assert!(matches!(
        client
            .edit_interaction_original("app-77", "tok-inter-0123456789", "hello")
            .await,
        SendOutcome::Delivered { ref message_id } if message_id == "orig-1"
    ));
    assert!(matches!(
        client
            .send_interaction_followup("app-77", "tok-inter-0123456789", "more", true)
            .await,
        SendOutcome::Delivered { ref message_id } if message_id == "follow-1"
    ));
    assert_eq!(*seen_auth.lock().unwrap(), vec![None, None, None]);

    // Path segment rejects query/fragment/percent smuggling
    assert!(matches!(
        client
            .edit_interaction_original("app-77", "bad?tok=1", "nope")
            .await,
        SendOutcome::Permanent { status: 400, .. }
    ));
}

#[tokio::test]
async fn dm_limit_40003_backs_off_without_blocking_other_routes() {
    use super::rest::{DiscordRestError, DiscordToolApi};

    let app = Router::new()
        .route(
            "/channels/{id}/messages",
            post(
                |axum::extract::Path(id): axum::extract::Path<String>| async move {
                    let (status, retry) = match id.as_str() {
                        "timed" => (StatusCode::BAD_REQUEST, Some(1.75)),
                        "long" => (StatusCode::FORBIDDEN, Some(9999.0)),
                        "uncertain" => (StatusCode::BAD_GATEWAY, None),
                        _ => (StatusCode::BAD_REQUEST, None),
                    };
                    (
                        status,
                        axum::Json(json!({"code":40003,"retry_after":retry,"global":true})),
                    )
                },
            ),
        )
        .route(
            "/users/@me/channels",
            post(|| async {
                (
                    StatusCode::BAD_REQUEST,
                    [("retry-after", "12")],
                    axum::Json(json!({"code":40003})),
                )
            }),
        );
    let client = DiscordRestClient::with_base_url(spawn_axum(app).await).unwrap();
    let token = SecretToken::new("test-only".into());
    for (id, expected) in [
        ("timed", 1750),
        ("long", 300_000),
        ("fallback", 60_000),
        ("uncertain", 0),
    ] {
        let result = client
            .send_message(
                &token,
                &DiscordSendMessageRequest {
                    channel_id: id.into(),
                    content: "hello".into(),
                    reply_to_message_id: None,
                    components: None,
                },
            )
            .await;
        if expected == 0 {
            assert!(matches!(result, SendOutcome::Ambiguous { .. }));
        } else {
            assert!(
                matches!(result, SendOutcome::Retryable { retry_after_ms, .. } if retry_after_ms == expected),
                "{result:?}"
            );
        }
    }
    let result = client
        .request(&token, "POST", "/users/@me/channels", None)
        .await;
    assert!(matches!(
        result,
        Err(DiscordRestError::RateLimited {
            retry_after_ms: 12_000
        })
    ));
    assert_eq!(client.rate_limiter().stats().total_429s, 0);
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(
        dir.path(),
        "discord.sqlite",
        |dir| {
            super::config_store::DiscordStateStore::open(dir.join("discord.sqlite")).unwrap();
        },
    );
}

/// Every message stores its dedup key; without the periodic clean-up expired ones stayed until the connection was deleted.
#[test]
fn expired_dedup_keys_are_removed_while_new_ones_arrive() {
    use super::config_store::{DiscordDedupKeyKind, DiscordStateStore};
    let store = DiscordStateStore::open_in_memory().unwrap();
    let record = |value: &str, at: u64| {
        store
            .record_dedup_key("conn", DiscordDedupKeyKind::MessageId, value, at)
            .unwrap();
    };
    let kept = |value: &str| -> bool {
        store
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM discord_dedup_keys WHERE key_value = ?1",
                [value],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
            == 1
    };
    record("expired", 1_000);
    record("live", 2_000);
    let now = 1_000 + DISCORD_DEDUP_TTL_MS;
    for i in 0..128 {
        record(&format!("new-{i}"), now);
        // Other writes to the store must not use up the turn of the dedup clean-up.
        store.maybe_maintain_locked(&store.lock());
    }
    assert!(!kept("expired"), "an expired key is removed");
    assert!(kept("live"), "a key inside its 24 hours stays");
    assert!(kept("new-0"));
}

/// The first clean-up of an old store may find years of keys: it deletes a bounded part and the next ones go on.
#[test]
fn a_large_backlog_of_expired_dedup_keys_is_removed_in_parts() {
    let store = super::config_store::DiscordStateStore::open_in_memory().unwrap();
    store
        .lock()
        .execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1500)
             INSERT INTO discord_dedup_keys SELECT 'conn', 'old', 'old-' || i, 0, 1 FROM n;",
        )
        .unwrap();
    let expired = || -> i64 {
        store
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM discord_dedup_keys WHERE key_kind = 'old'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    let write = |from: i64| {
        for i in from..from + 128 {
            store
                .record_dedup_key(
                    "conn",
                    super::config_store::DiscordDedupKeyKind::MessageId,
                    &format!("new-{i}"),
                    10_000,
                )
                .unwrap();
        }
    };
    write(0);
    assert_eq!(expired(), 500, "one clean-up deletes at most its limit");
    write(1_000);
    assert_eq!(expired(), 0, "the next one finishes the backlog");
}

#[test]
fn gateway_caches_guild_and_channel_names_without_api_calls() {
    let mut state = GatewaySessionState::default();
    let token = SecretToken::new("token".into());
    let guild_create = parse_gateway_frame(
        r#"{"op":0,"t":"GUILD_CREATE","s":1,"d":{"id":"g-1","name":"GOAT HQ","channels":[{"id":"c-1","name":"eng-ops"}],"threads":[{"id":"th-1","name":"release-cut"}]}}"#,
    )
    .unwrap();
    assert_eq!(
        state.on_frame(guild_create, &token, DISCORD_DEFAULT_INTENTS, 0.5),
        GatewayAction::None
    );
    let msg_frame = parse_gateway_frame(
        r#"{"op":0,"t":"MESSAGE_CREATE","s":2,"d":{"id":"m-1","guild_id":"g-1","channel_id":"c-1","content":"hello","author":{"id":"u-1","username":"alice","global_name":"Alice Lin"}}}"#,
    )
    .unwrap();
    let GatewayAction::InboundMessage(msg) =
        state.on_frame(msg_frame, &token, DISCORD_DEFAULT_INTENTS, 0.5)
    else {
        panic!("expected inbound message");
    };
    assert_eq!(msg.guild_name.as_deref(), Some("GOAT HQ"));
    assert_eq!(msg.channel_name.as_deref(), Some("eng-ops"));
    assert_eq!(msg.author_username, "Alice Lin");
}
