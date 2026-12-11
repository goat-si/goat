use axum::routing::get;
use axum::{Json, Router};
use goat2_contracts::{
    BotId, ChannelAuthMode, ChannelConnectionMode, ChannelCredentialsInput, RuntimeMode,
    SecretPlaintext, TELEGRAM_CONVERSATION_THREAD_PREFIX, TELEGRAM_UNLINKED_THREAD_PREFIX,
};
use serde_json::json;

use super::bot_api::{
    SendMediaRequest, SendMessageOutcome, TelegramApiError, TelegramBotApiClient,
};
use super::config_store::{
    RedeemTelegramLinkOutcome, TELEGRAM_LINK_LOCKOUT_MS, TelegramConversation,
    TelegramOutboxConfig, TelegramOutboxEnqueueRequest,
};
use super::format::{
    MARKDOWN_V2_SPECIAL_CHARS, TELEGRAM_CHUNK_CODE_POINTS, build_conversation_key,
    chunk_telegram_text, chunk_telegram_text_with_limit, convert_markdown_tables_to_bullets,
    escape_markdown_v2, markdown_to_telegram_html, normalize_message_thread_id, parse_chat_id,
    parse_link_command, parse_reply_to_message_id, parse_start_payload,
    validate_reply_to_message_id,
};
use super::manager::{
    MANAGED_ATTACHMENT_CAPABILITY_NOTE, MANAGED_ATTACHMENT_INBOUND_NOTICE, TelegramAuthDenyReason,
    TelegramChannelManager, TelegramCompleteDeeplinkRequest, TelegramConfigureByobRequest,
    TelegramInboundAttachmentMeta, TelegramInboundEvent, TelegramIngestOutcome,
    TelegramUpdateRoutingRequest,
};
use super::rate_limit::{TelegramRateLimitConfig, TelegramRateLimiter, is_group_chat_id};

pub(super) async fn spawn_mock_telegram(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

pub(super) fn byob_request(id: &str, token: &str) -> TelegramConfigureByobRequest {
    TelegramConfigureByobRequest {
        connection_id: Some(id.into()),
        enabled: true,
        credentials: Some(ChannelCredentialsInput {
            bot_token: Some(SecretPlaintext::new(token)),
            ..Default::default()
        }),
        ..Default::default()
    }
}

pub(super) fn sample_event(
    connection_id: &str,
    lease_seq: u64,
    chat_id: &str,
    user_id: &str,
    text: &str,
) -> TelegramInboundEvent {
    TelegramInboundEvent {
        connection_id: connection_id.into(),
        holder_machine_id: "mac-1".into(),
        lease_seq,
        update_id: Some(100),
        callback_query_id: None,
        chat_id: chat_id.into(),
        chat_title: None,
        message_thread_id: None,
        is_direct_message: true,
        user_id: user_id.into(),
        user_display_name: Some("Jun".into()),
        is_bot: false,
        message_id: "55".into(),
        text: text.into(),
        requested_runtime_mode: None,
        attachments: Vec::new(),
        active_bot_ids: None,
    }
}

#[test]
fn chunker_respects_3900_codepoints_and_reopens_code_fences() {
    let code_body = "fn main() { println!(\"안녕🚀\"); }\n".repeat(180);
    let md = format!("Intro\n```rust\n{code_body}```\nOutro");
    assert!(md.chars().count() > TELEGRAM_CHUNK_CODE_POINTS);

    let chunks = chunk_telegram_text(&md);
    assert!(chunks.len() >= 2);
    for (idx, chunk) in chunks.iter().enumerate() {
        let count = chunk.chars().count();
        assert!(
            count <= TELEGRAM_CHUNK_CODE_POINTS,
            "chunk {idx} exceeded 3900 code points: {count}"
        );
    }
    assert!(chunks[0].ends_with("```"));
    assert!(chunks[1].starts_with("```rust\n"));

    let small = "```python\nprint(1)\nprint(2)\nprint(3)\nprint(4)\nprint(5)\n```";
    let small_chunks = chunk_telegram_text_with_limit(small, 35);
    assert!(small_chunks.len() >= 2);
    for chunk in &small_chunks {
        assert!(chunk.chars().count() <= 35, "chunk too long: {chunk:?}");
    }
    assert!(small_chunks[0].ends_with("```"));
    assert!(small_chunks[1].starts_with("```python\n"));
}

#[test]
fn markdown_to_html_cjk_table_and_markdown_v2_18_char_escaping() {
    let md = "# 제목 <test>\n\
| 항목 | 상태 |\n\
| --- | --- |\n\
| 배포 | 완료 |\n\
| 검토 | 대기 |\n\
\n\
> 인용 **강조** & `inline <tag>`\n\
Use **bold**, *italic*, ~~strike~~, foo_bar_baz, [docs](https://example.com/?a=1&b=\"2\").\n\
```rust\nlet x = a < b && c > d;\n```";

    let bullets = convert_markdown_tables_to_bullets(md);
    assert!(bullets.contains("- **항목:** 배포 · **상태:** 완료"));
    assert!(bullets.contains("- **항목:** 검토 · **상태:** 대기"));
    assert!(!bullets.contains("| --- |"));

    let html = markdown_to_telegram_html(md);
    assert!(html.contains("<b>제목 &lt;test&gt;</b>"));
    assert!(html.contains(
        "<blockquote>인용 <b>강조</b> &amp; <code>inline &lt;tag&gt;</code></blockquote>"
    ));
    assert!(html.contains("<b>bold</b>"));
    assert!(html.contains("<i>italic</i>"));
    assert!(html.contains("<s>strike</s>"));
    assert!(html.contains("foo_bar_baz"));
    assert!(html.contains("<a href=\"https://example.com/?a=1&amp;b=&quot;2&quot;\">docs</a>"));
    assert!(html.contains(
        "<pre><code class=\"language-rust\">let x = a &lt; b &amp;&amp; c &gt; d;</code></pre>"
    ));

    assert_eq!(MARKDOWN_V2_SPECIAL_CHARS.len(), 18);
    let all_18: String = MARKDOWN_V2_SPECIAL_CHARS.iter().collect();
    let escaped = escape_markdown_v2(&all_18);
    for ch in MARKDOWN_V2_SPECIAL_CHARS {
        let pair = format!("\\{ch}");
        assert!(escaped.contains(&pair), "missing escaped {pair}");
    }
    assert_eq!(escaped.chars().count(), 36);
}

#[test]
fn general_topic_omission_strict_ids_and_command_parsers() {
    assert_eq!(normalize_message_thread_id(None), None);
    assert_eq!(normalize_message_thread_id(Some(1)), None);
    assert_eq!(normalize_message_thread_id(Some(0)), None);
    assert_eq!(normalize_message_thread_id(Some(-5)), None);
    assert_eq!(normalize_message_thread_id(Some(42)), Some(42));

    assert_eq!(build_conversation_key("-100123", Some(1)), "-100123");
    assert_eq!(
        build_conversation_key("-100123", Some(42)),
        "-100123:topic:42"
    );

    assert_eq!(validate_reply_to_message_id(Some(99)).unwrap(), Some(99));
    assert!(validate_reply_to_message_id(Some(0)).is_err());
    assert!(validate_reply_to_message_id(Some(-1)).is_err());
    assert_eq!(parse_reply_to_message_id("123").unwrap(), 123);
    assert!(parse_reply_to_message_id("+123").is_err());
    assert!(parse_reply_to_message_id("123abc").is_err());
    assert!(parse_reply_to_message_id("0").is_err());

    assert_eq!(parse_chat_id("-1001234567890").unwrap(), -1001234567890);
    assert!(parse_chat_id("0").is_err());
    assert!(parse_chat_id("abc").is_err());

    assert_eq!(
        parse_start_payload("/start AbC_123-xyZ"),
        Some("AbC_123-xyZ")
    );
    assert_eq!(
        parse_start_payload("/start@GoatBot nonce_99"),
        Some("nonce_99")
    );
    assert_eq!(parse_start_payload("/start"), None);
    assert_eq!(parse_start_payload("/start bad!char"), None);
    assert_eq!(
        parse_start_payload(&format!("/start {}", "a".repeat(65))),
        None
    );
    assert_eq!(parse_start_payload("/start ok extra"), None);

    assert_eq!(
        parse_link_command("link ABCD1234EFGH"),
        Some("ABCD1234EFGH")
    );
    assert_eq!(
        parse_link_command("/link ABCD1234EFGH"),
        Some("ABCD1234EFGH")
    );
    assert_eq!(parse_link_command("link"), None);
}

#[test]
fn rate_limiter_enforces_per_chat_per_group_global_and_retry_after() {
    let rl = TelegramRateLimiter::new(TelegramRateLimitConfig::default());
    assert!(!is_group_chat_id(1001));
    assert!(is_group_chat_id(-100999));

    assert!(rl.try_acquire(1001, false, 10_000).is_ok());
    assert_eq!(rl.try_acquire(1001, false, 10_200), Err(800));
    assert!(rl.try_acquire(1001, false, 11_000).is_ok());

    let group_id = -100_555;
    for i in 0..20 {
        let ts = 20_000 + i * 1_500;
        assert!(rl.try_acquire(group_id, true, ts).is_ok(), "msg {i} failed");
    }
    assert!(rl.try_acquire(group_id, true, 20_000 + 20 * 1_500).is_err());

    let rl_global = TelegramRateLimiter::default();
    for chat in 1..=30 {
        assert!(rl_global.try_acquire(chat, false, 50_000).is_ok());
    }
    assert!(rl_global.try_acquire(31, false, 50_100).is_err());
    assert!(rl_global.try_acquire(31, false, 51_001).is_ok());

    let until = rl_global.record_retry_after(Some(77), 12, 60_000);
    assert_eq!(until, 72_000);
    let (global_snap, chat_snap) = rl_global.snapshot_retry_afters(60_500);
    assert_eq!(global_snap, None);
    assert_eq!(chat_snap, vec![(77, 72_000)]);

    let restored = TelegramRateLimiter::default();
    restored.restore_retry_after(Some(77), 72_000);
    assert_eq!(restored.try_acquire(77, false, 65_000), Err(7_000));
    assert!(restored.try_acquire(77, false, 72_000).is_ok());
}

#[tokio::test]
async fn start_deeplink_pairing_five_attempt_lockout_and_unlink_outbox_purge() {
    let app = Router::new().route(
        "/bot{token}/getMe",
        get(|| async {
            Json(json!({
                "ok": true,
                "result": { "id": 700, "username": "pair_bot", "first_name": "Pair" }
            }))
        }),
    );
    let dir = tempfile::tempdir().unwrap();
    let mgr = TelegramChannelManager::open_in_memory(
        dir.path(),
        TelegramBotApiClient::new(spawn_mock_telegram(app).await),
        TelegramOutboxConfig::default(),
    )
    .unwrap();
    mgr.configure_byob(byob_request("tg-pair", "700:ABCdefToken123"))
        .await
        .unwrap();
    let lease = mgr.leases().acquire("tg-pair", "mac-1", 10_000).unwrap();

    let denied = mgr
        .admit_event(
            sample_event("tg-pair", lease.lease_seq, "42", "42", "hi"),
            10_000,
        )
        .unwrap();
    assert_eq!(
        denied,
        TelegramIngestOutcome::Denied {
            reason: TelegramAuthDenyReason::AccountNotLinked,
        }
    );

    let issued = mgr
        .issue_link_code("tg-pair", "acct-owner", 10_000)
        .unwrap();
    assert_eq!(
        issued.deep_link_url.as_deref(),
        Some(format!("https://t.me/pair_bot?start={}", issued.code).as_str())
    );

    for i in 1..=4 {
        let res = mgr
            .admit_event(
                sample_event(
                    "tg-pair",
                    lease.lease_seq,
                    "999",
                    "999",
                    "/start WRONGCODE000",
                ),
                10_000 + i * 100,
            )
            .unwrap();
        assert_eq!(
            res,
            TelegramIngestOutcome::LinkCodeRejected {
                attempts_remaining: 5 - i as u32,
                reply_chat_id: "999".into(),
                reply_message_thread_id: None,
            }
        );
    }
    let locked = mgr
        .admit_event(
            sample_event(
                "tg-pair",
                lease.lease_seq,
                "999",
                "999",
                "/start WRONGCODE000",
            ),
            10_500,
        )
        .unwrap();
    assert_eq!(
        locked,
        TelegramIngestOutcome::LinkCodeLockedOut {
            retry_after_ms: TELEGRAM_LINK_LOCKOUT_MS,
            reply_chat_id: "999".into(),
            reply_message_thread_id: None,
        }
    );
    assert!(matches!(
        mgr.redeem_link_code("tg-pair", "999", None, &issued.code, 10_600)
            .unwrap(),
        RedeemTelegramLinkOutcome::LockedOut { .. }
    ));

    let paired = mgr
        .admit_event(
            sample_event(
                "tg-pair",
                lease.lease_seq,
                "42",
                "42",
                &format!("/start {}", issued.code),
            ),
            11_000,
        )
        .unwrap();
    assert_eq!(
        paired,
        TelegramIngestOutcome::AccountLinked {
            goat_account_id: "acct-owner".into(),
            external_user_id: "42".into(),
            reply_chat_id: "42".into(),
            reply_message_thread_id: None,
        }
    );

    let mut msg = sample_event("tg-pair", lease.lease_seq, "42", "42", "hello goat");
    msg.update_id = Some(200);
    let TelegramIngestOutcome::Accepted(accepted) = mgr.admit_event(msg.clone(), 11_100).unwrap()
    else {
        panic!("expected Accepted");
    };
    assert!(accepted.linked);
    assert_eq!(
        accepted.suggested_thread_id_prefix,
        TELEGRAM_CONVERSATION_THREAD_PREFIX
    );
    assert!(matches!(
        mgr.admit_event(msg.clone(), 11_200).unwrap(),
        TelegramIngestOutcome::Accepted(_)
    ));
    mgr.commit_admitted(&accepted.dedup_keys, 11_200).unwrap();
    assert_eq!(
        mgr.admit_event(msg, 11_300).unwrap(),
        TelegramIngestOutcome::Duplicate
    );

    // Callback query dedup works independently of update_id.
    let mut cb_ev = sample_event("tg-pair", lease.lease_seq, "42", "42", "approve");
    cb_ev.update_id = Some(201);
    cb_ev.callback_query_id = Some("cbq-99".into());
    let TelegramIngestOutcome::Accepted(cb_acc) = mgr.admit_event(cb_ev.clone(), 11_350).unwrap()
    else {
        panic!("expected callback query accepted");
    };
    mgr.commit_admitted(&cb_acc.dedup_keys, 11_350).unwrap();
    cb_ev.update_id = Some(202);
    assert_eq!(
        mgr.admit_event(cb_ev, 11_360).unwrap(),
        TelegramIngestOutcome::Duplicate
    );

    for (key, chat, user) in [("k1", "42", "42"), ("k2", "-100", "42"), ("k3", "88", "88")] {
        mgr.enqueue_reply(
            TelegramOutboxEnqueueRequest {
                connection_id: "tg-pair".into(),
                idempotency_key: key.into(),
                lease_seq: lease.lease_seq,
                chat_id: chat.into(),
                message_thread_id: None,
                reply_to_message_id: None,
                target_external_user_id: Some(user.into()),
                text: "queued".into(),
                parse_mode: None,
                max_attempts: None,
            },
            11_400,
        )
        .unwrap();
    }
    let unlink = mgr.unlink_user("tg-pair", "42").unwrap();
    assert!(unlink.unlinked);
    assert_eq!(unlink.purged_outbox_count, 2);
    let remaining = mgr.store().list_outbox("tg-pair").unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].target_external_user_id.as_deref(), Some("88"));
}

#[tokio::test]
async fn managed_mode_metadata_only_no_token_leak_and_failsafe_remove_connection() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = TelegramChannelManager::open_in_memory(
        dir.path(),
        TelegramBotApiClient::default(),
        TelegramOutboxConfig::default(),
    )
    .unwrap();

    let cfg = mgr
        .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
            connection_id: Some("tg-managed".into()),
            chat_id: "-1004242".into(),
            chat_title: Some("Team Forum".into()),
            bot_id: Some("999000".into()),
            bot_username: Some("GoatCloudBot".into()),
            target_bot_id: Some(BotId::new("bot-alpha")),
            linked_external_user_id: Some("101".into()),
            linked_goat_account_id: Some("acct-1".into()),
            now_ms: 5_000,
        })
        .unwrap();
    assert_eq!(cfg.mode, ChannelConnectionMode::OAuthManaged);
    assert!(!cfg.has_bot_token);
    assert!(!cfg.attachment_capability.inbound_direct);
    assert!(!cfg.attachment_capability.outbound_direct);
    assert_eq!(
        cfg.attachment_capability.note.as_deref(),
        Some(MANAGED_ATTACHMENT_CAPABILITY_NOTE)
    );

    assert_eq!(
        mgr.api()
            .get_file(
                ChannelConnectionMode::OAuthManaged,
                "999000:MANAGEDSECRET",
                "file-1"
            )
            .await
            .unwrap_err(),
        TelegramApiError::ManagedAttachmentUnsupported
    );
    let media_res = mgr
        .api()
        .send_document(
            ChannelConnectionMode::OAuthManaged,
            "999000:MANAGEDSECRET",
            &SendMediaRequest {
                chat_id: -1004242,
                message_thread_id: None,
                reply_to_message_id: None,
                caption: None,
                parse_mode: None,
                filename: "a.txt",
                content_type: "text/plain",
                bytes: b"hi",
            },
        )
        .await;
    assert!(matches!(
        media_res,
        SendMessageOutcome::PermanentError {
            status_code: 403,
            ..
        }
    ));

    let (_, lease) = mgr.reconnect("tg-managed", "mac-1", 6_000).unwrap();
    let mut ev = sample_event("tg-managed", lease.lease_seq, "-1004242", "101", "see doc");
    ev.is_direct_message = false;
    ev.message_thread_id = Some(88);
    ev.attachments.push(TelegramInboundAttachmentMeta {
        file_id: "BQACAgIAAxk".into(),
        file_name: Some("spec.pdf".into()),
        mime_type: Some("application/pdf".into()),
        file_size: Some(4096),
    });
    let TelegramIngestOutcome::Accepted(accepted) = mgr.admit_event(ev, 6_100).unwrap() else {
        panic!("expected accepted");
    };
    assert_eq!(accepted.conversation_key, "-1004242:topic:88");
    assert_eq!(accepted.bound_bot_id, Some(BotId::new("bot-alpha")));
    assert!(accepted.byob_attachments.is_empty());
    assert_eq!(accepted.managed_attachment_notices.len(), 1);
    assert_eq!(
        accepted.managed_attachment_notices[0].notice,
        MANAGED_ATTACHMENT_INBOUND_NOTICE
    );

    mgr.store()
        .insert_or_get_conversation(&TelegramConversation {
            connection_id: "tg-managed".into(),
            conversation_key: "-1004242:topic:88".into(),
            thread_id: "thr_telegram_topic88".into(),
            pinned_bot_id: Some(BotId::new("bot-deleted")),
            chat_id: "-1004242".into(),
            message_thread_id: Some(88),
            notified_seq: 0,
            created_at_ms: 6_200,
        })
        .unwrap();
    let mut ev2 = sample_event("tg-managed", lease.lease_seq, "-1004242", "101", "hello");
    ev2.is_direct_message = false;
    ev2.message_thread_id = Some(88);
    ev2.update_id = Some(101);
    ev2.active_bot_ids = Some(vec![BotId::new("bot-alpha")]);
    assert!(matches!(
        mgr.admit_event(ev2, 6_300).unwrap(),
        TelegramIngestOutcome::PinnedBotDeleted { ref notice, .. }
            if notice.contains("bot-deleted was deleted")
    ));

    mgr.update_routing(TelegramUpdateRoutingRequest {
        connection_id: "tg-managed".into(),
        auth_mode: Some(ChannelAuthMode::Workspace),
        unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
        ..Default::default()
    })
    .unwrap();
    let mut unlinked_ev = sample_event("tg-managed", lease.lease_seq, "-1004242", "777", "ask");
    unlinked_ev.is_direct_message = false;
    unlinked_ev.update_id = Some(102);
    unlinked_ev.requested_runtime_mode = Some(RuntimeMode::FullAccess);
    let TelegramIngestOutcome::Accepted(unlinked_acc) =
        mgr.admit_event(unlinked_ev, 6_400).unwrap()
    else {
        panic!("expected workspace unlinked accepted");
    };
    assert!(!unlinked_acc.linked);
    assert_eq!(
        unlinked_acc.effective_runtime_mode,
        RuntimeMode::ApprovalRequired
    );
    assert_eq!(
        unlinked_acc.suggested_thread_id_prefix,
        TELEGRAM_UNLINKED_THREAD_PREFIX
    );

    let removed = mgr
        .remove_connection(
            "tg-managed",
            Some("mac-1"),
            Some(lease.lease_seq),
            7_000,
            |_, _| async { Err("bridge offline while revoking 123456:SECRETTOKEN123".into()) },
        )
        .await
        .unwrap();
    assert_eq!(removed.connection_id, "tg-managed");
    let warning = removed.remote_revoke_warning.unwrap();
    assert!(warning.contains("bridge offline"));
    assert!(!warning.contains("123456:SECRETTOKEN123"));
    assert!(mgr.get_connection("tg-managed").unwrap().is_none());
    assert!(mgr.store().get_connection("tg-managed").unwrap().is_none());
}
