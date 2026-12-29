//! Integration tests for `DiscordChannelManager`: BYOB live verification + secret redaction,
//! OAuth Managed attachment capabilities, `ambiguous` outbox non-retry, `Linked`-default admission,
//! 5-attempt link-code lockout, `unlink_user` outbox purge, and fail-safe `remove_connection`.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use goat2_contracts::{
    BotId, ChannelAuthMode, ChannelBotBinding, ChannelConnectionMode, ChannelConnectionStatus,
    DISCORD_CONVERSATION_THREAD_PREFIX, DISCORD_UNLINKED_THREAD_PREFIX, RuntimeMode,
};
use serde_json::json;

use super::tests::spawn_axum;
use super::*;
use crate::secrets::store::{FileSecretStore, SecretStore};

impl DiscordChannelManager {
    pub(crate) fn configure_test_mentions(&self, config: &str) {
        *self.bot_mentions.lock().unwrap() = super::bot_mentions::Policy::from_config(config);
    }
}

fn make_manager(base_url: &str, dir: &tempfile::TempDir) -> DiscordChannelManager {
    let api: Arc<dyn DiscordApiClient> =
        Arc::new(DiscordRestClient::with_base_url(base_url).unwrap());
    let lease_backend: Arc<dyn DiscordLeaseBackend> = Arc::new(InMemoryDiscordLeaseBackend::new());
    DiscordChannelManager::open_at(
        dir.path().join("data"),
        dir.path().join("secrets"),
        api,
        lease_backend,
    )
    .unwrap()
}

fn sample_event(conn_id: &str, lease_seq: u64, msg_id: &str, user_id: &str) -> DiscordInboundEvent {
    DiscordInboundEvent {
        connection_id: conn_id.to_owned(),
        holder_machine_id: "mac-host-1".to_owned(),
        lease_seq,
        message_id: Some(msg_id.to_owned()),
        interaction_id: None,
        guild_id: Some("guild-1".to_owned()),
        guild_name: None,
        channel_id: "chan-1".to_owned(),
        channel_name: None,
        discord_thread_id: None,
        is_direct_message: false,
        user_id: user_id.to_owned(),
        username: Some("alice".to_owned()),
        author_is_bot: false,
        text: "hello goat".to_owned(),
        has_attachments: false,
        requested_runtime_mode: None,
    }
}

struct FailingUnbinder;

#[async_trait]
impl DiscordBridgeUnbinder for FailingUnbinder {
    async fn unbind_guild(&self, _connection_id: &str, _guild_id: &str) -> Result<(), String> {
        Err(
            "bridge offline: Bot MTIzNDU2Nzg5MDEyMzQ1Njc4OTAxMg.AbCdEf.0123456789abcdef0123456789abc"
                .into(),
        )
    }
}

#[tokio::test]
async fn byob_live_verify_persists_secret_and_redacts_invalid_token_errors() {
    let valid_token = "MTIzNDU2Nzg5MDEyMzQ1Njc4OTAxMg.AbCdEf.0123456789abcdef0123456789abcdef";
    let bad_token = "MTk5OTk5OTk5OTk5OTk5OTk5OTk5OQ.ZyXwVu.9999999999abcdef9999999999abcdef";

    let valid_expected = format!("Bot {valid_token}");
    let app = Router::new().route(
        "/users/@me",
        get(move |headers: HeaderMap| {
            let expected = valid_expected.clone();
            async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth == expected {
                    (
                        StatusCode::OK,
                        axum::Json(json!({ "id": "bot-42", "username": "goat_discord_bot" })),
                    )
                        .into_response()
                } else {
                    (
                        StatusCode::UNAUTHORIZED,
                        axum::Json(json!({ "message": format!("401: Unauthorized for {auth}") })),
                    )
                        .into_response()
                }
            }
        }),
    );

    let base = spawn_axum(app).await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = make_manager(&base, &dir);

    let err = mgr
        .configure_byob(DiscordConfigureByobRequest {
            connection_id: "disc-1".into(),
            enabled: true,
            bot_token: Some(bad_token.into()),
            ..Default::default()
        })
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        !msg.contains(bad_token),
        "error leaked raw bot token: {msg}"
    );
    assert!(mgr.list_connections().unwrap().is_empty());

    let cfg = mgr
        .configure_byob(DiscordConfigureByobRequest {
            connection_id: "disc-1".into(),
            enabled: true,
            bot_token: Some(valid_token.into()),
            guild_id: Some("guild-1".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(cfg.mode, ChannelConnectionMode::Byob);
    assert!(cfg.has_bot_token);
    assert_eq!(cfg.bot_handle.as_deref(), Some("goat_discord_bot"));
    assert!(cfg.attachment_capability.inbound_direct);
    assert!(cfg.attachment_capability.outbound_direct);
    let encoded = serde_json::to_string(&cfg).unwrap();
    assert!(!encoded.contains(valid_token));

    let managed = mgr
        .complete_oauth_managed(DiscordCompleteOAuthRequest {
            connection_id: "disc-managed".into(),
            guild_id: "guild-99".into(),
            guild_name: Some("GOAT HQ".into()),
            bot_user_id: Some("managed-bot-1".into()),
            bot_handle: Some("GOAT".into()),
            target_bot_id: Some(BotId::new("goat")),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(managed.mode, ChannelConnectionMode::OAuthManaged);
    assert!(!managed.has_bot_token);
    assert!(managed.attachment_capability.inbound_direct);
    assert!(!managed.attachment_capability.outbound_direct);
    assert_eq!(
        managed.attachment_capability.note.as_deref(),
        Some(DISCORD_MANAGED_ATTACHMENT_NOTE)
    );
}

#[tokio::test]
async fn outbox_never_auto_retries_ambiguous_after_5xx() {
    let calls = Arc::new(Mutex::new(0u32));
    let c = calls.clone();
    let app = Router::new()
        .route(
            "/users/@me",
            get(|| async { axum::Json(json!({ "id": "bot-1", "username": "goat" })) }),
        )
        .route(
            "/channels/{id}/messages",
            post(move || {
                let c = c.clone();
                async move {
                    *c.lock().unwrap() += 1;
                    (StatusCode::BAD_GATEWAY, "502 bad gateway")
                }
            }),
        );

    let base = spawn_axum(app).await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = make_manager(&base, &dir);
    mgr.configure_byob(DiscordConfigureByobRequest {
        connection_id: "disc-1".into(),
        enabled: true,
        bot_token: Some("valid-token".into()),
        guild_id: Some("guild-1".into()),
        ..Default::default()
    })
    .await
    .unwrap();

    let lease = mgr.leases().acquire("disc-1", "mac-host-1", 1_000).unwrap();
    let enq = mgr
        .enqueue_outbox_reply(
            DiscordOutboxEnqueueRequest {
                connection_id: "disc-1".into(),
                idempotency_key: "reply-1".into(),
                lease_seq: lease.lease_seq,
                channel_id: "chan-1".into(),
                discord_thread_id: None,
                reply_to_message_id: None,
                target_external_user_id: Some("u1".into()),
                text: "once only".into(),
                max_attempts: Some(5),
            },
            "mac-host-1",
            1_000,
        )
        .unwrap();
    assert!(enq.created);

    let flushed = flush_one_by_one(&mgr, "disc-1", "mac-host-1", lease.lease_seq, 1_100, 10).await;
    assert_eq!(flushed.len(), 1);
    assert_eq!(flushed[0].status, DiscordOutboxStatus::Ambiguous);
    assert_eq!(*calls.lock().unwrap(), 1);

    let flushed_again =
        flush_one_by_one(&mgr, "disc-1", "mac-host-1", lease.lease_seq, 10_000, 10).await;
    assert!(flushed_again.is_empty());
    assert_eq!(*calls.lock().unwrap(), 1);
}

async fn flush_one_by_one(
    mgr: &DiscordChannelManager,
    connection_id: &str,
    holder_machine_id: &str,
    lease_seq: u64,
    now_ms: u64,
    limit: usize,
) -> Vec<DiscordOutboxEntry> {
    let token = mgr.load_bot_token(connection_id).unwrap().unwrap();
    let secrets = [token.expose()];
    let mut results = Vec::new();
    for _ in 0..limit {
        mgr.leases()
            .verify_fence(connection_id, holder_machine_id, lease_seq, now_ms)
            .unwrap();
        let Some(due) = mgr.store().next_due_outbox(connection_id, now_ms).unwrap() else {
            break;
        };
        let Some(entry) = mgr.store().claim_outbox(&due, lease_seq, now_ms).unwrap() else {
            break;
        };
        let target_channel = entry
            .discord_thread_id
            .as_deref()
            .unwrap_or(&entry.channel_id)
            .to_owned();
        let outcome = mgr
            .api()
            .send_message(
                &token,
                &DiscordSendMessageRequest {
                    channel_id: target_channel,
                    content: entry.text.clone(),
                    reply_to_message_id: entry.reply_to_message_id.clone(),
                    components: None,
                },
            )
            .await;
        let updated = match outcome {
            SendOutcome::Delivered { message_id } => mgr
                .store()
                .mark_outbox_delivered(&entry.outbox_id, lease_seq, &message_id, now_ms)
                .unwrap(),
            SendOutcome::Retryable {
                message,
                retry_after_ms,
            } => mgr
                .store()
                .mark_outbox_retryable(
                    &entry.outbox_id,
                    lease_seq,
                    &message,
                    Some(retry_after_ms),
                    &secrets,
                    now_ms,
                )
                .unwrap(),
            SendOutcome::Permanent { message, .. } => mgr
                .store()
                .mark_outbox_permanent_failed(
                    &entry.outbox_id,
                    lease_seq,
                    &message,
                    &secrets,
                    now_ms,
                )
                .unwrap(),
            SendOutcome::Ambiguous { message } => mgr
                .store()
                .mark_outbox_ambiguous(&entry.outbox_id, lease_seq, &message, &secrets, now_ms)
                .unwrap(),
        };
        results.push(updated);
    }
    results
}

#[tokio::test]
async fn admission_enforces_linked_default_workspace_ceiling_dedup_and_pinned_deleted_bot() {
    let app = Router::new().route(
        "/users/@me",
        get(|| async { axum::Json(json!({ "id": "bot-1", "username": "goat" })) }),
    );
    let base = spawn_axum(app).await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = make_manager(&base, &dir);
    mgr.configure_byob(DiscordConfigureByobRequest {
        connection_id: "disc-1".into(),
        enabled: true,
        bot_token: Some("valid-token".into()),
        guild_id: Some("guild-1".into()),
        bot_bindings: Some(vec![ChannelBotBinding {
            scope_id: "chan-1".into(),
            bot_id: BotId::new("bot-alpha"),
            label: Some("Alpha".into()),
        }]),
        ..Default::default()
    })
    .await
    .unwrap();
    let lease = mgr.leases().acquire("disc-1", "mac-host-1", 1_000).unwrap();

    let mut bot = sample_event("disc-1", lease.lease_seq, "automation", "22");
    bot.channel_id = "11".into();
    bot.author_is_bot = true;
    bot.text = "<@bot-1> status?".into();
    bot.requested_runtime_mode = Some(RuntimeMode::FullAccess);
    assert_eq!(
        mgr.admit_event(bot.clone(), None, 1010).unwrap(),
        DiscordIngestOutcome::OwnMessage
    );
    mgr.configure_test_mentions("disc-1:11:22");
    for text in ["<@bot-1> /approve", "/link secret", "> <@bot-1> quote"] {
        let mut denied = bot.clone();
        denied.text = text.into();
        assert_eq!(
            mgr.admit_event(denied, None, 1020).unwrap(),
            DiscordIngestOutcome::OwnMessage
        );
    }
    let DiscordIngestOutcome::Accepted(input) = mgr.admit_event(bot.clone(), None, 1030).unwrap()
    else {
        panic!("expected automation question")
    };
    assert!(!input.linked && input.goat_account_id.is_none());
    assert_eq!(input.effective_runtime_mode, RuntimeMode::ApprovalRequired);
    assert_eq!(input.conversation_key, "guild-1:11:automation:22");
    mgr.commit_admitted(&input.dedup_keys, 1040).unwrap();
    assert!(matches!(
        mgr.admit_event(bot, None, 1050).unwrap(),
        DiscordIngestOutcome::Duplicate { .. }
    ));

    let denied = mgr
        .admit_event(
            sample_event("disc-1", lease.lease_seq, "m1", "u-unlinked"),
            None,
            1_100,
        )
        .unwrap();
    assert_eq!(
        denied,
        DiscordIngestOutcome::Denied {
            reason: DiscordAuthDenyReason::AccountNotLinked
        }
    );

    mgr.update_routing(DiscordUpdateRoutingRequest {
        connection_id: "disc-1".into(),
        auth_mode: Some(ChannelAuthMode::Workspace),
        unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
        ..Default::default()
    })
    .unwrap();
    let admitted = mgr
        .admit_event(
            sample_event("disc-1", lease.lease_seq, "m2", "u-unlinked"),
            None,
            1_200,
        )
        .unwrap();
    let accepted = match admitted {
        DiscordIngestOutcome::Accepted(a) => a,
        other => panic!("expected Accepted, got {other:?}"),
    };
    assert!(!accepted.linked);
    assert_eq!(
        accepted.effective_runtime_mode,
        RuntimeMode::ApprovalRequired
    );
    assert!(
        accepted
            .suggested_thread_id
            .starts_with(DISCORD_UNLINKED_THREAD_PREFIX)
    );
    assert_eq!(accepted.target_bot_id, Some(BotId::new("bot-alpha")));

    assert!(matches!(
        mgr.admit_event(
            sample_event("disc-1", lease.lease_seq, "m2", "u-unlinked"),
            None,
            1_250
        )
        .unwrap(),
        DiscordIngestOutcome::Accepted(_)
    ));
    mgr.commit_admitted(&accepted.dedup_keys, 1_260).unwrap();
    assert_eq!(
        mgr.admit_event(
            sample_event("disc-1", lease.lease_seq, "m2", "u-unlinked"),
            None,
            1_270
        )
        .unwrap(),
        DiscordIngestOutcome::Duplicate {
            key_kind: DiscordDedupKeyKind::MessageId
        }
    );

    mgr.store()
        .link_user(
            "disc-1",
            "u-linked",
            "acct-1",
            RuntimeMode::FullAccess,
            Some("Jun"),
            1_300,
        )
        .unwrap();
    let linked_ev = mgr
        .admit_event(
            sample_event("disc-1", lease.lease_seq, "m3", "u-linked"),
            None,
            1_310,
        )
        .unwrap();
    let linked_acc = match linked_ev {
        DiscordIngestOutcome::Accepted(a) => a,
        other => panic!("expected Accepted, got {other:?}"),
    };
    assert!(linked_acc.linked);
    assert!(
        linked_acc
            .suggested_thread_id
            .starts_with(DISCORD_CONVERSATION_THREAD_PREFIX)
    );

    mgr.store()
        .insert_or_get_conversation(&DiscordConversation {
            connection_id: "disc-1".into(),
            conversation_key: "guild-1:chan-1".into(),
            thread_id: linked_acc.suggested_thread_id.clone(),
            pinned_bot_id: Some(BotId::new("bot-retired")),
            guild_id: Some("guild-1".into()),
            channel_id: "chan-1".into(),
            discord_thread_id: None,
            notified_seq: 0,
            created_at_ms: 1_320,
        })
        .unwrap();

    let mut catalog = DiscordBotCatalog::default();
    catalog
        .deleted_bots
        .insert("bot-retired".into(), "ResearchBot".into());
    let notice = mgr
        .admit_event(
            sample_event("disc-1", lease.lease_seq, "m4", "u-linked"),
            Some(&catalog),
            1_330,
        )
        .unwrap();
    assert_eq!(
        notice,
        DiscordIngestOutcome::BotNotice {
            conversation_key: "guild-1:chan-1".into(),
            message: "ResearchBot was deleted. Restore it in GOAT or start a new Discord thread."
                .into(),
        }
    );
}

#[tokio::test]
async fn link_code_five_attempt_lockout_unlink_outbox_purge_and_failsafe_remove() {
    let app = Router::new().route(
        "/users/@me",
        get(|| async { axum::Json(json!({ "id": "bot-1", "username": "goat" })) }),
    );
    let base = spawn_axum(app).await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = make_manager(&base, &dir);
    mgr.configure_byob(DiscordConfigureByobRequest {
        connection_id: "disc-1".into(),
        enabled: true,
        bot_token: Some("valid-token".into()),
        guild_id: Some("guild-1".into()),
        ..Default::default()
    })
    .await
    .unwrap();

    let issued = mgr.issue_link_code("disc-1", "acct-owner", 10_000).unwrap();
    for attempt in 1..=4 {
        let res = mgr
            .redeem_link_code(
                "disc-1",
                "u-brute",
                "WRONGCODE123",
                None,
                10_000 + attempt * 100,
            )
            .unwrap();
        assert_eq!(
            res,
            RedeemLinkOutcome::InvalidOrExpired {
                remaining_attempts: 5 - attempt as u32
            }
        );
    }
    let fifth = mgr
        .redeem_link_code("disc-1", "u-brute", "WRONGCODE123", None, 10_500)
        .unwrap();
    let locked_until = match fifth {
        RedeemLinkOutcome::LockedOut { locked_until_ms } => locked_until_ms,
        other => panic!("expected LockedOut on 5th failure, got {other:?}"),
    };
    let during_lock = mgr
        .redeem_link_code("disc-1", "u-brute", &issued.code, None, 10_600)
        .unwrap();
    assert_eq!(
        during_lock,
        RedeemLinkOutcome::LockedOut {
            locked_until_ms: locked_until
        }
    );
    let linked = mgr
        .redeem_link_code("disc-1", "u-good", &issued.code, Some("GoodUser"), 10_700)
        .unwrap();
    assert_eq!(
        linked,
        RedeemLinkOutcome::Linked {
            account_id: "acct-owner".into()
        }
    );

    let lease = mgr
        .leases()
        .acquire("disc-1", "mac-host-1", 11_000)
        .unwrap();
    mgr.enqueue_outbox_reply(
        DiscordOutboxEnqueueRequest {
            connection_id: "disc-1".into(),
            idempotency_key: "k-good".into(),
            lease_seq: lease.lease_seq,
            channel_id: "dm-good".into(),
            discord_thread_id: None,
            reply_to_message_id: None,
            target_external_user_id: Some("u-good".into()),
            text: "for u-good".into(),
            max_attempts: None,
        },
        "mac-host-1",
        11_000,
    )
    .unwrap();
    mgr.enqueue_outbox_reply(
        DiscordOutboxEnqueueRequest {
            connection_id: "disc-1".into(),
            idempotency_key: "k-other".into(),
            lease_seq: lease.lease_seq,
            channel_id: "dm-other".into(),
            discord_thread_id: None,
            reply_to_message_id: None,
            target_external_user_id: Some("u-other".into()),
            text: "for u-other".into(),
            max_attempts: None,
        },
        "mac-host-1",
        11_000,
    )
    .unwrap();

    let early = mgr.issue_link_code("disc-1", "acct-owner", 11_100).unwrap();
    let unlink = mgr.unlink_user("disc-1", "u-good").unwrap();
    assert!(unlink.removed);
    assert_eq!(unlink.purged_outbox_rows, 1);
    // Neither a code from before the unlink nor a new one links this person again.
    let late = mgr.issue_link_code("disc-1", "acct-owner", 11_200).unwrap();
    for code in [&early.code, &late.code] {
        assert!(matches!(
            mgr.redeem_link_code("disc-1", "u-good", code, None, 11_300)
                .unwrap(),
            RedeemLinkOutcome::LockedOut { .. }
        ));
    }
    assert!(mgr.store().list_user_links("disc-1").unwrap().is_empty());
    // The refused code is not used up: another person can redeem it.
    assert!(matches!(
        mgr.redeem_link_code("disc-1", "u-new", &early.code, None, 11_400)
            .unwrap(),
        RedeemLinkOutcome::Linked { .. }
    ));
    let remaining = mgr.store().list_outbox("disc-1").unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].idempotency_key, "k-other");

    let removed = mgr
        .remove_connection_with_unbinder("disc-1", Some(&FailingUnbinder))
        .await
        .unwrap();
    assert_eq!(removed.connection_id, "disc-1");
    let warning = removed.remote_revoke_warning.expect("expected warning");
    assert!(
        !warning.contains("MTIzNDU2Nzg5MDEyMzQ1Njc4OTAxMg"),
        "warning leaked token: {warning}"
    );
    assert!(mgr.get_connection("disc-1").unwrap().is_none());
    assert!(mgr.store().list_outbox("disc-1").unwrap().is_empty());

    let secrets = FileSecretStore::open(dir.path().join("secrets")).unwrap();
    assert!(
        secrets
            .get(&bot_token_secret_name("disc-1"))
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn lifecycle_ping_reconnect_disconnect_listed_scope_and_dm_link_flow() {
    let app = Router::new()
        .route(
            "/users/@me",
            get(|| async { axum::Json(json!({ "id": "bot-1", "username": "goat_bot" })) }),
        )
        .route(
            "/guilds/{gid}/channels",
            get(|| async {
                axum::Json(json!([
                    { "id": "chan-allowed", "name": "ops", "type": 0, "position": 0 }
                ]))
            }),
        );
    let base = spawn_axum(app).await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = make_manager(&base, &dir);
    mgr.configure_byob(DiscordConfigureByobRequest {
        connection_id: "disc-life".into(),
        enabled: true,
        bot_token: Some("valid-token".into()),
        guild_id: Some("guild-1".into()),
        channel_scope: Some(goat2_contracts::ChannelScope::Listed),
        allowed_scope_ids: Some(vec!["chan-allowed".into()]),
        ..Default::default()
    })
    .await
    .unwrap();

    let (ping, _) = mgr.test_ping("disc-life").await.unwrap();
    assert!(ping.ok && ping.ready);
    assert_eq!(ping.bot_handle.as_deref(), Some("goat_bot"));

    let scopes = mgr.list_scopes("disc-life").await.unwrap();
    assert_eq!(scopes.len(), 1);
    assert_eq!(scopes[0].id, "chan-allowed");

    let (_, lease1) = mgr.reconnect("disc-life", "mac-host-1", 1_000).unwrap();
    let (_, lease2) = mgr.reconnect("disc-life", "mac-host-1", 2_000).unwrap();
    assert!(lease2.lease_seq > lease1.lease_seq);
    let (snapshot, _) = mgr.get_connection("disc-life").unwrap().unwrap();
    assert_eq!(snapshot.reconnect_attempts, Some(2));
    mgr.record_runtime_status(
        "disc-life",
        ChannelConnectionStatus::Reconnecting,
        Some("transport reset".into()),
    )
    .unwrap();
    let (snapshot, _) = mgr.get_connection("disc-life").unwrap().unwrap();
    assert_eq!(snapshot.reconnect_attempts, Some(3));

    // Stale lease is rejected on inbound admission.
    assert!(matches!(
        mgr.admit_event(
            sample_event("disc-life", lease1.lease_seq, "m0", "u1"),
            None,
            2_100
        )
        .unwrap(),
        DiscordIngestOutcome::RejectedStaleLease { .. }
    ));

    // DM `link <CODE>` links the user through `admit_event`.
    let code = mgr.issue_link_code("disc-life", "acct-1", 2_200).unwrap();
    let mut dm_link = sample_event("disc-life", lease2.lease_seq, "m-link", "u1");
    dm_link.is_direct_message = true;
    dm_link.guild_id = None;
    dm_link.channel_id = "dm-u1".into();
    dm_link.text = format!("link {}", code.code);
    assert_eq!(
        mgr.admit_event(dm_link, None, 2_300).unwrap(),
        DiscordIngestOutcome::AccountLinked {
            account_id: "acct-1".into(),
            external_user_id: "u1".into(),
        }
    );

    // Listed channel scope rejects unlisted channel and admits allowed channel.
    let mut unlisted = sample_event("disc-life", lease2.lease_seq, "m-deny", "u1");
    unlisted.channel_id = "chan-other".into();
    assert_eq!(
        mgr.admit_event(unlisted, None, 2_400).unwrap(),
        DiscordIngestOutcome::Denied {
            reason: DiscordAuthDenyReason::ChannelNotAllowed {
                channel_id: "chan-other".into()
            }
        }
    );
    let mut allowed = sample_event("disc-life", lease2.lease_seq, "m-allow", "u1");
    allowed.channel_id = "chan-allowed".into();
    assert!(matches!(
        mgr.admit_event(allowed, None, 2_450).unwrap(),
        DiscordIngestOutcome::Accepted(_)
    ));

    // Disconnect releases lease and marks connection disabled.
    let disconnected = mgr
        .disconnect("disc-life", "mac-host-1", Some(lease2.lease_seq), 2_500)
        .unwrap();
    assert!(!disconnected.enabled);
    assert!(matches!(
        mgr.admit_event(
            sample_event("disc-life", lease2.lease_seq, "m-after", "u1"),
            None,
            2_600
        )
        .unwrap(),
        DiscordIngestOutcome::RejectedStaleLease { .. }
    ));
}

#[tokio::test]
async fn managed_slash_commands_guild_link_and_dm_workspace_auth_fence() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = make_manager("http://127.0.0.1:1", &dir);
    mgr.complete_oauth_managed(DiscordCompleteOAuthRequest {
        connection_id: "disc-managed".into(),
        guild_id: "g-1".into(),
        guild_name: Some("Managed Guild".into()),
        bot_user_id: Some("bot-1".into()),
        bot_handle: Some("GOAT#6642".into()),
        target_bot_id: None,
        ..Default::default()
    })
    .unwrap();
    let lease = mgr
        .leases()
        .acquire("disc-managed", "mac-host-1", 1_000)
        .unwrap();

    // 1. /link <code> works in a guild slash interaction (not only in DMs!)
    let issued = mgr.issue_link_code("disc-managed", "owner", 1_100).unwrap();
    let mut guild_link = sample_event("disc-managed", lease.lease_seq, "m-skip", "u-guild-1");
    guild_link.message_id = None;
    guild_link.interaction_id = Some("int-link-1".into());
    guild_link.guild_id = Some("g-1".into());
    guild_link.is_direct_message = false;
    guild_link.text = format!("/link {}", issued.code);
    assert_eq!(
        mgr.admit_event(guild_link, None, 1_200).unwrap(),
        DiscordIngestOutcome::AccountLinked {
            account_id: "owner".into(),
            external_user_id: "u-guild-1".into(),
        }
    );

    // 2. /goat <prompt> strips the /goat command prefix cleanly
    let mut goat_cmd = sample_event("disc-managed", lease.lease_seq, "m-skip", "u-guild-1");
    goat_cmd.message_id = None;
    goat_cmd.interaction_id = Some("int-goat-1".into());
    goat_cmd.guild_id = Some("g-1".into());
    goat_cmd.text = "/goat hello world".into();
    let acc = match mgr.admit_event(goat_cmd, None, 1_300).unwrap() {
        DiscordIngestOutcome::Accepted(a) => a,
        other => panic!("expected Accepted, got {other:?}"),
    };
    assert_eq!(acc.text, "hello world");

    // 3. Even under Workspace mode, an unlinked DM MUST be denied (no guild membership proof)
    mgr.update_routing(DiscordUpdateRoutingRequest {
        connection_id: "disc-managed".into(),
        auth_mode: Some(ChannelAuthMode::Workspace),
        ..Default::default()
    })
    .unwrap();
    let mut unlinked_dm = sample_event("disc-managed", lease.lease_seq, "m-skip", "u-stranger");
    unlinked_dm.message_id = None;
    unlinked_dm.interaction_id = Some("int-dm-unlinked".into());
    unlinked_dm.guild_id = None;
    unlinked_dm.is_direct_message = true;
    unlinked_dm.channel_id = "dm-stranger".into();
    unlinked_dm.text = "/goat sneak in".into();
    assert_eq!(
        mgr.admit_event(unlinked_dm, None, 1_400).unwrap(),
        DiscordIngestOutcome::Denied {
            reason: DiscordAuthDenyReason::AccountNotLinked,
        }
    );
}
