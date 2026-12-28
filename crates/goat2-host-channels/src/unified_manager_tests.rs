use super::*;
use crate::app_event_sink::{AppEventAdmission, AppEventEnvelope, AppEventSink, AppEventSinkError};
use crate::discord::{
    DiscordApiClient, DiscordBotIdentity, DiscordGatewayBotInfo, DiscordOutboundFile,
    DiscordOutboxStatus, DiscordRestError, DiscordSendMessageRequest, SecretToken, SendOutcome,
};
use crate::telegram::{TelegramBotApiClient, TelegramOutboxStatus};
use crate::unified_runtime::{
    AcceptedInbound, ChannelReplyItem, OnAccepted, ReplyItems, UnifiedChannelInboundSink,
    UnifiedInboundMessage,
};
use axum::{
    Json, Router,
    extract::ws::{Message as AxumMsg, WebSocketUpgrade},
    http::{HeaderMap, StatusCode, Uri},
    routing::{any, get, post},
};
use futures_util::StreamExt as _;
use goat2_contracts::{
    AppEventProvider, ChannelAuthMode, ChannelCredentialsInput, ChannelScope, RuntimeMode,
    SecretPlaintext, SlackOutboxStatus, ThreadId,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::mpsc;

fn channel_body(msg: &UnifiedInboundMessage) -> &str {
    assert!(!msg.text.contains("GOAT_UNTRUSTED_CHANNEL_IDENTITY"));
    match &msg.input_source {
        goat2_contracts::InputSource::Slack { connection_id, .. }
        | goat2_contracts::InputSource::Discord { connection_id, .. }
        | goat2_contracts::InputSource::Telegram { connection_id, .. } => {
            assert_eq!(connection_id, &msg.connection_id);
        }
        goat2_contracts::InputSource::Sidecar { slot_id, .. } => {
            assert_eq!(slot_id, &msg.connection_id);
        }
        _ => panic!("expected an external channel source"),
    }
    &msg.text
}

const TEST_TIMEOUT: Duration = Duration::from_secs(5);

struct RecordingDiscordApi {
    gateway_url: String,
    sent_tx: mpsc::UnboundedSender<DiscordSendMessageRequest>,
}

impl RecordingDiscordApi {
    fn new(url: impl Into<String>) -> (Self, mpsc::UnboundedReceiver<DiscordSendMessageRequest>) {
        let (sent_tx, sent_rx) = mpsc::unbounded_channel();
        (
            Self {
                gateway_url: url.into(),
                sent_tx,
            },
            sent_rx,
        )
    }
}

#[async_trait]
impl DiscordApiClient for RecordingDiscordApi {
    async fn verify_bot_token(
        &self,
        _: &SecretToken,
    ) -> Result<DiscordBotIdentity, DiscordRestError> {
        Ok(DiscordBotIdentity {
            bot_user_id: "9001".into(),
            username: "GoatDiscord".into(),
            discriminator: None,
            global_name: None,
        })
    }
    async fn get_gateway_bot(
        &self,
        _: &SecretToken,
    ) -> Result<DiscordGatewayBotInfo, DiscordRestError> {
        Ok(DiscordGatewayBotInfo {
            url: self.gateway_url.clone(),
            shards: 1,
            session_start_limit: None,
        })
    }
    async fn list_guild_channels(
        &self,
        _: &SecretToken,
        _: &str,
    ) -> Result<Vec<ChannelScopeOption>, DiscordRestError> {
        Ok(vec![ChannelScopeOption {
            id: "C1".into(),
            name: "general".into(),
            is_private: false,
            is_member: true,
            kind: Some("text".into()),
        }])
    }
    async fn send_message(&self, _: &SecretToken, req: &DiscordSendMessageRequest) -> SendOutcome {
        let _ = self.sent_tx.send(req.clone());
        SendOutcome::Delivered {
            message_id: "m1".into(),
        }
    }
    async fn send_message_with_file(
        &self,
        _: &SecretToken,
        _: &str,
        _: Option<&str>,
        _: Option<&str>,
        _: &DiscordOutboundFile,
    ) -> SendOutcome {
        SendOutcome::Delivered {
            message_id: "m2".into(),
        }
    }
    async fn send_interaction_followup_with_file(
        &self,
        _: &str,
        _: &str,
        _: Option<&str>,
        _: &DiscordOutboundFile,
    ) -> SendOutcome {
        SendOutcome::Delivered {
            message_id: "m3".into(),
        }
    }
    async fn trigger_typing(&self, _: &SecretToken, _: &str) -> Result<(), DiscordRestError> {
        Ok(())
    }
    async fn add_reaction(
        &self,
        _: &SecretToken,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<(), DiscordRestError> {
        Ok(())
    }
    async fn remove_own_reaction(
        &self,
        _: &SecretToken,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<(), DiscordRestError> {
        Ok(())
    }
}

struct MockSink {
    inbound_tx: mpsc::UnboundedSender<UnifiedInboundMessage>,
    updates_rx: Mutex<Option<mpsc::UnboundedReceiver<ThreadId>>>,
    updates_tx: mpsc::UnboundedSender<ThreadId>,
    replies: Mutex<BTreeMap<String, Vec<(u64, String)>>>,
    creds: Option<(String, String)>,
    /// Client request ids of the inputs in the log.
    accepted: Mutex<std::collections::BTreeSet<String>>,
    /// The Hub does not confirm what the thread accepted.
    unconfirmed: AtomicBool,
    /// Nothing is accepted.
    refuses: AtomicBool,
}

#[derive(Default)]
struct RecordingAppEventSink {
    events: Mutex<Vec<AppEventEnvelope>>,
    attempts: AtomicUsize,
    fail: AtomicBool,
}

impl RecordingAppEventSink {
    fn snapshot(&self) -> Vec<AppEventEnvelope> {
        self.events.lock().unwrap().clone()
    }
}

impl AppEventSink for RecordingAppEventSink {
    fn accept_app_event(
        &self,
        event: AppEventEnvelope,
    ) -> Result<AppEventAdmission, AppEventSinkError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err(AppEventSinkError::Retryable("test failure".into()));
        }
        self.events.lock().unwrap().push(event);
        Ok(AppEventAdmission::default())
    }
}

impl MockSink {
    fn new(
        creds: Option<(String, String)>,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<UnifiedInboundMessage>) {
        let (inbound_tx, inbound_rx) = mpsc::unbounded_channel();
        let (updates_tx, updates_rx) = mpsc::unbounded_channel();
        (
            Arc::new(Self {
                inbound_tx,
                updates_rx: Mutex::new(Some(updates_rx)),
                updates_tx,
                replies: Mutex::new(BTreeMap::new()),
                creds,
                accepted: Mutex::default(),
                unconfirmed: AtomicBool::new(false),
                refuses: AtomicBool::new(false),
            }),
            inbound_rx,
        )
    }
    fn emit_bot_reply(&self, tid: &ThreadId, seq: u64, text: impl Into<String>) {
        self.replies
            .lock()
            .unwrap()
            .entry(tid.as_str().to_owned())
            .or_default()
            .push((seq, text.into()));
        let _ = self.updates_tx.send(tid.clone());
    }
}

#[async_trait]
impl UnifiedChannelInboundSink for MockSink {
    async fn deliver_inbound(
        &self,
        msg: UnifiedInboundMessage,
        accepted: OnAccepted<'_>,
    ) -> Result<ThreadId, String> {
        let tid = ThreadId::new(
            msg.existing_thread_id
                .clone()
                .unwrap_or_else(|| msg.suggested_thread_id.clone()),
        );
        if self.refuses.load(Ordering::SeqCst) {
            return Err("Hub is not writable".into());
        }
        let id = msg.client_request_id.clone();
        let repeated = !self.accepted.lock().unwrap().insert(id);
        let _ = self.inbound_tx.send(msg);
        accepted(AcceptedInbound {
            thread: &tid,
            repeated,
            running: false,
        });
        if self.unconfirmed.load(Ordering::SeqCst) {
            return Err("Hub writes still active".into());
        }
        Ok(tid)
    }
    fn subscribe_thread_updates(&self) -> Option<mpsc::UnboundedReceiver<ThreadId>> {
        self.updates_rx.lock().unwrap().take()
    }
    async fn read_thread_reply_items(
        &self,
        tid: &ThreadId,
        after: u64,
    ) -> Result<ReplyItems, String> {
        let g = self.replies.lock().unwrap();
        let rows: Vec<_> = g
            .get(tid.as_str())
            .into_iter()
            .flatten()
            .filter(|(s, _)| *s > after)
            .map(|(seq, text)| ChannelReplyItem {
                seq: *seq,
                run_id: None,
                text: text.clone(),
                is_result: true,
            })
            .collect();
        let last = rows.last().map_or(after, |r| r.seq);
        Ok((rows, last))
    }
    fn entitlement_credentials(&self) -> Option<(String, String)> {
        self.creds.clone()
    }
}

async fn spawn_router(app: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(l, app).await;
    });
    format!("http://{addr}")
}

fn test_ctx() -> ChannelOpContext {
    ChannelOpContext {
        entitlement_jwt: Some("jwt-1".into()),
        node_id: Some("node-1".into()),
        local_host_base_url: Some("http://127.0.0.1:4242".into()),
        holder_machine_id: Some("m1".into()),
        slack_bridge: None,
    }
}

fn build_mgr(
    dir: &std::path::Path,
    d_api: impl DiscordApiClient + 'static,
    tg_url: Option<String>,
    bridge_url: &str,
) -> UnifiedBotChannelsManager {
    build_mgr_with_pending(
        dir,
        d_api,
        tg_url,
        bridge_url,
        Arc::new(PendingChannelOAuthStore::default()),
    )
}

fn build_mgr_with_pending(
    dir: &std::path::Path,
    d_api: impl DiscordApiClient + 'static,
    tg_url: Option<String>,
    bridge_url: &str,
    pending: Arc<PendingChannelOAuthStore>,
) -> UnifiedBotChannelsManager {
    let (sd, td) = (dir.join("channels/slack"), dir.join("channels/telegram"));
    let mut tg = TelegramChannelManager::open_at(
        &td,
        td.join("secrets"),
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .unwrap();
    if let Some(u) = tg_url {
        tg = tg.with_api_client(TelegramBotApiClient::new(u));
    }
    UnifiedBotChannelsManager::with_parts(
        Arc::new(
            SlackChannelManager::open_at(
                &sd,
                sd.join("secrets"),
                Arc::new(InMemoryControlLeaseBackend::new()),
            )
            .unwrap(),
        ),
        Arc::new(SlackOAuthTokenStore::open(sd.join("secrets")).unwrap()),
        Arc::new(
            DiscordChannelManager::open_at(
                dir,
                dir.join("channels/discord/secrets"),
                Arc::new(d_api),
                Arc::new(InMemoryDiscordLeaseBackend::new()),
            )
            .unwrap(),
        ),
        Arc::new(tg),
        pending,
        BridgeHttpClient::new(BridgeClientConfig::from_base_url(bridge_url).unwrap()).unwrap(),
        dir.to_path_buf(),
    )
}

async fn make_standard_mgr(
    dir: &std::path::Path,
    fail_unbind: Arc<AtomicBool>,
    slack_invalid: Arc<AtomicBool>,
    slack_hits: Arc<AtomicUsize>,
) -> UnifiedBotChannelsManager {
    let b_app = Router::new().fallback(post(move |uri: Uri, Json(b): Json<Value>| {
        let fail = fail_unbind.clone();
        async move {
            match uri.path() {
                "/v1/channels/slack/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://slack.com/oauth/v2/authorize","stateJti":"jti-mock","expiresAt":1_900_000_000u64}))),
                "/v1/channels/discord/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://discord.com/oauth2/authorize","stateJti":"jti-mock","expiresAt":1_900_000_000u64}))),
                "/v1/channels/telegram/deeplink/start" => (StatusCode::OK, Json(json!({"deepLinkUrl":"https://t.me/GoatBot?start=n1","nonce":"n1","expiresAt":1_900_000_000u64}))),
                "/v1/channels/oauth/redeem" if b["platform"] == "slack" && b["handoffCode"].as_str().unwrap_or("").starts_with("slack-") && !b["hostState"].as_str().unwrap_or("").is_empty() => {
                    let (team, name) = if b["handoffCode"] == "slack-2" { ("T2BETA02", "Beta") } else { ("T1ACME01", "Acme") };
                    (StatusCode::OK, Json(json!({"handoff":{"platform":"slack","connectionId":"","teamId":team,"teamName":name,"botUserId":"U1BOT001","botToken":"xoxb-CANARY","refreshToken":"xoxe-CANARY","expiresIn":3600,"scope":"chat:write"}})))
                }
                "/v1/channels/oauth/redeem" if b["platform"] == "telegram" && b["handoffCode"].as_str() == Some("tg-verified-code") && b["hostState"].as_str() == Some("n1") => {
                    (StatusCode::OK, Json(json!({"handoff":{"platform":"telegram","connectionId":"tg-managed","chatId":"10042","telegramUserId":"55001","chatTitle":"Ops","botId":"777","botUsername":"GoatTgBot"}})))
                }
                "/v1/channels/oauth/redeem" if b["platform"] == "telegram" && b["handoffCode"].as_str() == Some("tg-verified-code") => {
                    (StatusCode::FORBIDDEN, Json(json!({"error":"state_mismatch","message":"hostState does not match Telegram deep-link nonce"})))
                }
                "/v1/channels/oauth/redeem" if b["platform"] == "discord" && b["handoffCode"].as_str().unwrap_or("").starts_with("disc-") && !b["hostState"].as_str().unwrap_or("").is_empty() => {
                    (StatusCode::OK, Json(json!({"handoff":{"platform":"discord","connectionId":"","guildId":"G_42","guildName":"Acme Guild","botUserId":"D_BOT"}})))
                }
                "/v1/channels/oauth/redeem" => (StatusCode::NOT_FOUND, Json(json!({"error":"handoff_not_found","message":"unverified handoff"}))),
                "/v1/channels/oauth/ack" => (StatusCode::OK, Json(json!({"ok":true,"acked":true}))),
                "/v1/channels/bindings/unbind" if fail.load(Ordering::SeqCst) => (StatusCode::BAD_GATEWAY, Json(json!({"error":"bridge_down","message":"offline"}))),
                "/v1/channels/bindings/unbind" => (StatusCode::OK, Json(json!({"ok":true}))),
                _ => (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"}))),
            }
        }
    }));
    let bridge_url = spawn_router(b_app).await;
    let sl_app = Router::new().route("/auth.test", post(move |hdr: HeaderMap| {
        let (inv, hits) = (slack_invalid.clone(), slack_hits.clone());
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            let auth = hdr.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
            if inv.load(Ordering::SeqCst) || !auth.starts_with("Bearer xoxb-") { Json(json!({"ok": false, "error": "invalid_auth"})) }
            else { Json(json!({"ok": true, "team_id": "T1ACME01", "user_id": "U1BOT001", "team": "Acme"})) }
        }
    }));
    let slack_url = spawn_router(sl_app).await;
    let tg_url = spawn_router(Router::new().fallback(any(|| async {
        Json(json!({"ok":true,"result":{"id":777,"is_bot":true,"first_name":"TG","username":"GoatTgBot"}}))
    }))).await;
    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    build_mgr(dir, d_api, Some(tg_url), &bridge_url).with_slack_api_base(slack_url)
}

async fn start_oauth(
    mgr: &UnifiedBotChannelsManager,
    p: ChannelPlatform,
    cid: Option<&str>,
    bot: Option<&str>,
    cb: Option<&str>,
    ctx: &ChannelOpContext,
) -> String {
    let BotChannelResult::OAuthStart { oauth_start } = mgr
        .handle_op(
            BotChannelOp::StartOAuth {
                platform: p,
                connection_id: cid.map(str::to_owned),
                target_bot_id: bot.map(BotId::new),
                callback_origin: cb.map(str::to_owned),
                client_surface: None,
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    oauth_start.state
}

#[tokio::test]
async fn unified_multi_platform_lifecycle_oauth_and_failsafe_remove() {
    let dir = tempfile::tempdir().unwrap();
    let (fail_unbind, slack_invalid, slack_hits) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let mgr = make_standard_mgr(
        dir.path(),
        fail_unbind.clone(),
        slack_invalid,
        slack_hits.clone(),
    )
    .await;
    let ctx = test_ctx();
    assert!(matches!(
        mgr.handle_op(
            BotChannelOp::StartOAuth {
                platform: ChannelPlatform::Slack,
                connection_id: None,
                target_bot_id: None,
                callback_origin: None,
                client_surface: None
            },
            ChannelOpContext::default()
        )
        .await,
        Err(UnifiedChannelError::NotAllowed(_))
    ));

    let s1 = start_oauth(&mgr, ChannelPlatform::Slack, None, Some("goat"), None, &ctx).await;
    assert_eq!(
        mgr.complete_loopback_callback(
            LoopbackOAuthCallback {
                state: Some(&s1),
                handoff: Some("slack-1"),
                platform: Some("slack"),
                ..Default::default()
            },
            ctx.clone()
        )
        .await
        .unwrap(),
        "Slack (Acme)"
    );
    let s2 = start_oauth(
        &mgr,
        ChannelPlatform::Slack,
        None,
        None,
        Some("manual"),
        &ctx,
    )
    .await;
    mgr.handle_op(
        BotChannelOp::CompleteOAuth {
            platform: ChannelPlatform::Slack,
            state: s2,
            handoff_code: SecretPlaintext::new("slack-2"),
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    let d1 = start_oauth(&mgr, ChannelPlatform::Discord, None, None, None, &ctx).await;
    assert_eq!(
        mgr.complete_loopback_callback(
            LoopbackOAuthCallback {
                state: Some(&d1),
                handoff: Some("disc-1"),
                ..Default::default()
            },
            ctx.clone()
        )
        .await
        .unwrap(),
        "Discord (Acme Guild)"
    );

    let tg_s = start_oauth(
        &mgr,
        ChannelPlatform::Telegram,
        Some("tg-managed"),
        Some("goat"),
        None,
        &ctx,
    )
    .await;
    let BotChannelResult::Connection {
        connection: tg_c,
        linked_users: tg_l,
    } = mgr
        .handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Telegram,
                state: tg_s,
                handoff_code: SecretPlaintext::new("tg-verified-code"),
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        (
            tg_c.external_scope_id.as_deref(),
            tg_l.len(),
            tg_l[0].external_user_id.as_str()
        ),
        (Some("10042"), 1, "55001")
    );

    mgr.handle_op(
        BotChannelOp::ConfigureByob {
            platform: ChannelPlatform::Telegram,
            connection_id: Some("tg-1".into()),
            enabled: true,
            auth_mode: Some(ChannelAuthMode::Linked),
            unlinked_runtime_mode_ceiling: None,
            channel_scope: Some(ChannelScope::All),
            allowed_scope_ids: None,
            bot_bindings: None,
            credentials: Some(ChannelCredentialsInput {
                bot_token: Some(SecretPlaintext::new("123456:ABCDEF_CANARY")),
                ..Default::default()
            }),
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    let BotChannelResult::Connections { connections } = mgr
        .handle_op(
            BotChannelOp::ListConnections { platform: None },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(connections.len(), 5);

    let BotChannelResult::Connection {
        connection: upd, ..
    } = mgr
        .handle_op(
            BotChannelOp::UpdateRouting {
                platform: ChannelPlatform::Slack,
                connection_id: "slack-T1ACME01".into(),
                enabled: Some(true),
                auth_mode: Some(ChannelAuthMode::Workspace),
                unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
                channel_scope: Some(ChannelScope::Listed),
                allowed_scope_ids: Some(vec!["C1".into()]),
                bot_bindings: None,
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(upd.auth_mode, ChannelAuthMode::Workspace);

    let BotChannelResult::Ping { ping, .. } = mgr
        .handle_op(
            BotChannelOp::TestPing {
                platform: ChannelPlatform::Slack,
                connection_id: "slack-T1ACME01".into(),
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(ping.ok && slack_hits.load(Ordering::SeqCst) == 1);
    mgr.handle_op(
        BotChannelOp::Reconnect {
            platform: ChannelPlatform::Discord,
            connection_id: "discord-G_42".into(),
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    let BotChannelResult::Scopes { scopes } = mgr
        .handle_op(
            BotChannelOp::ListScopes {
                platform: ChannelPlatform::Telegram,
                connection_id: "tg-managed".into(),
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(!scopes.is_empty());

    for (p, id) in [
        (ChannelPlatform::Slack, "slack-T1ACME01"),
        (ChannelPlatform::Discord, "discord-G_42"),
        (ChannelPlatform::Telegram, "tg-1"),
    ] {
        let BotChannelResult::LinkCode { link_code } = mgr
            .handle_op(
                BotChannelOp::IssueLinkCode {
                    platform: p,
                    connection_id: id.into(),
                },
                ctx.clone(),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(!link_code.code.is_empty());
        mgr.handle_op(
            BotChannelOp::UnlinkUser {
                platform: p,
                connection_id: id.into(),
                external_user_id: "U9".into(),
            },
            ctx.clone(),
        )
        .await
        .unwrap();
    }
    let BotChannelResult::Connection {
        connection: disc, ..
    } = mgr
        .handle_op(
            BotChannelOp::Disconnect {
                platform: ChannelPlatform::Telegram,
                connection_id: "tg-1".into(),
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(!disc.enabled);

    fail_unbind.store(true, Ordering::SeqCst);
    for (p, id) in [
        (ChannelPlatform::Discord, "discord-G_42"),
        (ChannelPlatform::Slack, "slack-T1ACME01"),
        (ChannelPlatform::Telegram, "tg-managed"),
    ] {
        let BotChannelResult::Removed {
            remote_revoke_warning,
            ..
        } = mgr
            .handle_op(
                BotChannelOp::RemoveConnection {
                    platform: p,
                    connection_id: id.into(),
                },
                ctx.clone(),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(remote_revoke_warning.is_some());
    }
    assert!(
        mgr.discord()
            .get_connection("discord-G_42")
            .unwrap()
            .is_none()
    );
    assert!(mgr.slack_oauth().load("slack-T1ACME01").unwrap().is_none());
    assert!(
        mgr.telegram()
            .get_connection("tg-managed")
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn forged_telegram_json_handoff_is_rejected_with_zero_writes() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = make_standard_mgr(
        dir.path(),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    )
    .await;
    let ctx = test_ctx();
    let state = start_oauth(
        &mgr,
        ChannelPlatform::Telegram,
        Some("tg-forged"),
        Some("goat"),
        None,
        &ctx,
    )
    .await;

    let err = mgr
        .handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Telegram,
                state,
                handoff_code: SecretPlaintext::new(r#"{"chatId":"999","externalUserId":"888"}"#),
            },
            ctx,
        )
        .await
        .expect_err("forged Telegram JSON handoff MUST be rejected");
    assert!(matches!(err, UnifiedChannelError::Upstream(_)));
    assert!(mgr.telegram().list_connections().unwrap().is_empty());
    assert!(
        mgr.telegram()
            .store()
            .list_linked_users("tg-forged")
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn slack_test_ping_probes_auth_test_and_fails_on_invalid_auth() {
    let dir = tempfile::tempdir().unwrap();
    let (slack_invalid, slack_hits) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let mgr = make_standard_mgr(
        dir.path(),
        Arc::new(AtomicBool::new(false)),
        slack_invalid.clone(),
        slack_hits.clone(),
    )
    .await;
    let ctx = test_ctx();
    let st = start_oauth(&mgr, ChannelPlatform::Slack, None, None, None, &ctx).await;
    mgr.handle_op(
        BotChannelOp::CompleteOAuth {
            platform: ChannelPlatform::Slack,
            state: st,
            handoff_code: SecretPlaintext::new("slack-1"),
        },
        ctx.clone(),
    )
    .await
    .unwrap();

    let BotChannelResult::Ping { ping: ok, .. } = mgr
        .handle_op(
            BotChannelOp::TestPing {
                platform: ChannelPlatform::Slack,
                connection_id: "slack-T1ACME01".into(),
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        ok.ok
            && ok.ready
            && ok.external_scope_id.as_deref() == Some("T1ACME01")
            && ok.bot_handle.as_deref() == Some("U1BOT001")
    );
    assert_eq!(slack_hits.load(Ordering::SeqCst), 1);

    slack_invalid.store(true, Ordering::SeqCst);
    let BotChannelResult::Ping { ping: bad, .. } = mgr
        .handle_op(
            BotChannelOp::TestPing {
                platform: ChannelPlatform::Slack,
                connection_id: "slack-T1ACME01".into(),
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        !bad.ok
            && !bad.ready
            && bad.status == ChannelConnectionStatus::Error
            && bad.message.contains("invalid_auth")
            && !bad.message.contains("xoxb-CANARY")
    );
    assert_eq!(slack_hits.load(Ordering::SeqCst), 2);

    mgr.slack_oauth().remove("slack-T1ACME01").unwrap();
    let BotChannelResult::Ping { ping: missing, .. } = mgr
        .handle_op(
            BotChannelOp::TestPing {
                platform: ChannelPlatform::Slack,
                connection_id: "slack-T1ACME01".into(),
            },
            ctx,
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        !missing.ok
            && !missing.ready
            && missing.status == ChannelConnectionStatus::Error
            && slack_hits.load(Ordering::SeqCst) == 2
    );
}

async fn discord_gateway_manager(
    dir: &std::path::Path,
) -> (
    UnifiedBotChannelsManager,
    mpsc::UnboundedReceiver<DiscordSendMessageRequest>,
) {
    let gw_app = Router::new().route("/", get(|ws: WebSocketUpgrade| async move {
        ws.on_upgrade(|mut s| async move {
            let _ = s.send(AxumMsg::Text(json!({"op": 10, "d": {"heartbeat_interval": 45_000}}).to_string().into())).await;
            while let Some(Ok(AxumMsg::Text(txt))) = s.next().await {
                if serde_json::from_str::<Value>(&txt).ok().and_then(|v| v["op"].as_u64()) == Some(2) {
                    let ready = json!({"op":0,"s":1,"t":"READY","d":{"session_id":"s1","resume_gateway_url":"","user":{"id":"9001","username":"GoatDiscord"}}});
                    let msg = json!({"op":0,"s":2,"t":"MESSAGE_CREATE","d":{"id":"msg-42","guild_id":"G100","channel_id":"CH200","author":{"id":"U777","username":"alice","bot":false},"content":"hello from discord gateway"}});
                    let _ = s.send(AxumMsg::Text(ready.to_string().into())).await;
                    let _ = s.send(AxumMsg::Text(msg.to_string().into())).await;
                }
            }
        })
    }));
    let gw_ws = spawn_router(gw_app).await.replacen("http://", "ws://", 1);
    let (d_api, sent_rx) = RecordingDiscordApi::new(gw_ws);
    let mgr = build_mgr(dir, d_api, None, "http://127.0.0.1:1")
        .with_outbox_flush_interval(Duration::from_millis(25));

    mgr.handle_op(
        BotChannelOp::ConfigureByob {
            platform: ChannelPlatform::Discord,
            connection_id: Some("disc-byob".into()),
            enabled: true,
            auth_mode: Some(ChannelAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
            channel_scope: Some(ChannelScope::All),
            allowed_scope_ids: None,
            bot_bindings: None,
            credentials: Some(ChannelCredentialsInput {
                bot_token: Some(SecretPlaintext::new("discord-byob-CANARY")),
                ..Default::default()
            }),
        },
        test_ctx(),
    )
    .await
    .unwrap();

    (mgr, sent_rx)
}

#[tokio::test]
async fn a_channel_counts_as_connected_only_while_it_works() {
    let dir = tempfile::tempdir().unwrap();
    let (mgr, _sent) = discord_gateway_manager(dir.path()).await;
    let set = |status, error: Option<&str>| {
        mgr.discord()
            .record_runtime_status("disc-byob", status, error.map(str::to_owned))
            .unwrap();
    };
    for (status, error, expected) in [
        (ChannelConnectionStatus::Connected, None, true),
        (ChannelConnectionStatus::Reconnecting, None, false),
        (ChannelConnectionStatus::Error, Some("invalid token"), false),
        (ChannelConnectionStatus::Connected, None, true),
    ] {
        set(status, error);
        // Slack and Telegram were never set up.
        assert_eq!(
            mgr.connected_channel_flags(),
            (false, expected, false),
            "{status:?}"
        );
    }
}

#[tokio::test]
async fn byob_discord_gateway_e2e_inbound_and_outbox_flush() {
    let dir = tempfile::tempdir().unwrap();
    let (mgr, mut sent_rx) = discord_gateway_manager(dir.path()).await;
    let ctx = test_ctx();
    let (sink, mut inbound_rx) = MockSink::new(None);
    let app_events = Arc::new(RecordingAppEventSink::default());
    mgr.set_app_event_sink(app_events.clone());
    mgr.start(sink.clone());

    let msg = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            msg.platform,
            msg.connection_id.as_str(),
            channel_body(&msg),
            msg.sender_id.as_str()
        ),
        (
            ChannelPlatform::Discord,
            "disc-byob",
            "hello from discord gateway",
            "U777"
        )
    );
    let events = app_events.snapshot();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].provider, AppEventProvider::Discord);
    assert_eq!(events[0].event_type, "message");
    assert_eq!(events[0].text, "hello from discord gateway");
    assert_eq!(events[0].dedup_key, "discord:disc-byob:msg-42");
    assert_eq!(events[0].payload["senderId"], "U777");
    assert!(events[0].ingress_signature_verified);

    sink.emit_bot_reply(
        &ThreadId::new(msg.suggested_thread_id),
        10,
        "reply back to discord",
    );
    let sent = tokio::time::timeout(TEST_TIMEOUT, sent_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (sent.channel_id.as_str(), sent.content.as_str()),
        ("CH200", "reply back to discord")
    );

    mgr.handle_op(
        BotChannelOp::Disconnect {
            platform: ChannelPlatform::Discord,
            connection_id: "disc-byob".into(),
        },
        ctx,
    )
    .await
    .unwrap();
    assert_eq!(mgr.supervisor().worker_count().0, 0);
    mgr.shutdown().await;
}

#[tokio::test]
async fn byob_telegram_polling_e2e_inbound_and_outbox_flush() {
    let dir = tempfile::tempdir().unwrap();
    let once = Arc::new(AtomicBool::new(false));
    let (sent_tx, mut sent_rx) = mpsc::unbounded_channel::<Value>();
    let tg_url = spawn_router(Router::new().fallback(any(move |uri: Uri, body: String| {
        let (once, stx) = (once.clone(), sent_tx.clone());
        async move {
            let p = uri.path();
            if p.ends_with("/getMe") { Json(json!({"ok":true,"result":{"id":777,"is_bot":true,"first_name":"TG","username":"GoatTgBot"}})) }
            else if p.ends_with("/getUpdates") && !once.swap(true, Ordering::SeqCst) {
                Json(json!({"ok":true,"result":[{"update_id":501,"message":{"message_id":88,"chat":{"id":444555,"type":"private","username":"bob"},"from":{"id":444555,"is_bot":false,"first_name":"Bob","username":"bob"},"date":1700000000,"text":"hello from telegram polling"}}]}))
            } else if p.ends_with("/getUpdates") { Json(json!({"ok":true,"result":[]})) }
            else if p.ends_with("/sendMessage") {
                let _ = stx.send(serde_json::from_str(&body).unwrap_or(Value::Null));
                Json(json!({"ok":true,"result":{"message_id":999}}))
            } else { Json(json!({"ok":true,"result":true})) }
        }
    }))).await;

    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, Some(tg_url), "http://127.0.0.1:1")
        .with_outbox_flush_interval(Duration::from_millis(25))
        .with_telegram_poll_timeout_secs(Some(1));
    let ctx = test_ctx();

    mgr.handle_op(
        BotChannelOp::ConfigureByob {
            platform: ChannelPlatform::Telegram,
            connection_id: Some("tg-byob".into()),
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
        ctx,
    )
    .await
    .unwrap();

    let (sink, mut inbound_rx) = MockSink::new(None);
    let app_events = Arc::new(RecordingAppEventSink::default());
    mgr.set_app_event_sink(app_events.clone());
    mgr.start(sink.clone());

    let msg = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            msg.platform,
            msg.connection_id.as_str(),
            channel_body(&msg),
            msg.sender_id.as_str()
        ),
        (
            ChannelPlatform::Telegram,
            "tg-byob",
            "hello from telegram polling",
            "444555"
        )
    );
    let events = app_events.snapshot();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].provider, AppEventProvider::Telegram);
    assert_eq!(events[0].event_type, "message.direct");
    assert_eq!(events[0].text, "hello from telegram polling");
    assert_eq!(events[0].dedup_key, "telegram:tg-byob:501");
    assert_eq!(events[0].payload["chatId"], "444555");
    assert_eq!(events[0].payload["text"], "hello from telegram polling");
    assert_eq!(events[0].payload["isDirect"], true);
    assert!(events[0].ingress_signature_verified);

    sink.emit_bot_reply(
        &ThreadId::new(msg.suggested_thread_id),
        12,
        "reply back to telegram",
    );
    let sent = tokio::time::timeout(TEST_TIMEOUT, sent_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent["chat_id"], 444555);
    assert!(
        sent["text"]
            .as_str()
            .unwrap()
            .contains("reply back to telegram")
    );
    mgr.shutdown().await;
}

#[tokio::test]
async fn managed_bridge_ws_routes_discord_telegram_slack_and_deeplink_bound() {
    let dir = tempfile::tempdir().unwrap();
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<()>();
    let (ack_tx, mut ack_rx) = mpsc::unbounded_channel::<String>();
    let bridge_url = spawn_router(Router::new()
        .route("/v1/host/connect", get(move |ws: WebSocketUpgrade| {
            let (dtx, atx) = (done_tx.clone(), ack_tx.clone());
            async move {
                ws.on_upgrade(move |mut s| async move {
                    let frames = [
                        json!({"type":"connected","expiresAt":1_900_000_000u64}),
                        json!({"type":"telegram_deeplink_bound","deliveryId":"del-evil","connectionId":"tg-evil","chatId":"666","nonce":"forged-nonce","telegramUserId":"999"}),
                        json!({"type":"telegram_deeplink_bound","deliveryId":"del-tg-bound","connectionId":"tg-ws-bound","chatId":"777888","nonce":"bridge-nonce-1","chatTitle":"WS Ops","botUsername":"GoatManagedBot","telegramUserId":"777001"}),
                        json!({"type":"inbound_event","deliveryId":"del-disc-1","event":{"platform":"discord","kind":"interaction","externalScopeId":"G_MANAGED","connectionId":"disc-managed","channelId":"C_DISC_1","interactionId":"int-100","senderId":"U_DISC_1","senderName":"dana","text":"/ask status","dedupKey":"discord:interaction:int-100"}}),
                        json!({"type":"inbound_event","deliveryId":"del-tg-1","event":{"platform":"telegram","kind":"message","externalScopeId":"777888","connectionId":"tg-ws-bound","channelId":"777888","messageId":"m-tg-1","senderId":"777001","senderName":"tina","text":"hello managed telegram","dedupKey":"telegram:update:9001"}}),
                        json!({"type":"inbound_event","deliveryId":"del-slk-1","event":{"platform":"slack","kind":"message","externalScopeId":"T1MGD001","connectionId":"slack-T1MGD001","channelId":"C1SLK001","messageId":"1700000001.000100","senderId":"U1SLK001","text":"hello managed slack","dedupKey":"slack:event:Ev0001"}}),
                    ];
                    for f in frames { let _ = s.send(AxumMsg::Text(f.to_string().into())).await; }
                    let _ = dtx.send(());
                    while let Some(Ok(AxumMsg::Text(t))) = s.next().await {
                        if let Ok(v) = serde_json::from_str::<Value>(&t) && v["type"] == "delivery_ack"
                            && let Some(id) = v["deliveryId"].as_str() { let _ = atx.send(id.to_owned()); }
                    }
                })
            }
        }))
        .fallback(post(|uri: Uri, Json(b): Json<Value>| async move {
            match uri.path() {
                "/v1/channels/slack/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://slack.com/o","stateJti":"jti-mock","expiresAt":1_900_000_000u64}))),
                "/v1/channels/discord/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://discord.com/o","stateJti":"jti-mock","expiresAt":1_900_000_000u64}))),
                "/v1/channels/telegram/deeplink/start" => (StatusCode::OK, Json(json!({"deepLinkUrl":"https://t.me/GoatManagedBot?start=bridge-nonce-1","nonce":"bridge-nonce-1","expiresAt":1_900_000_000u64}))),
                "/v1/channels/oauth/redeem" if b["platform"] == "slack" && b["handoffCode"] == "slack-mgd" && !b["hostState"].as_str().unwrap_or("").is_empty() => (StatusCode::OK, Json(json!({"handoff":{"platform":"slack","connectionId":"slack-T1MGD001","teamId":"T1MGD001","teamName":"ManagedSlack","botUserId":"U1BOT999","botToken":"xoxb-MGD-CANARY","expiresIn":3600,"scope":"chat:write"}}))),
                "/v1/channels/oauth/redeem" if b["platform"] == "discord" && b["handoffCode"] == "disc-mgd" && !b["hostState"].as_str().unwrap_or("").is_empty() => (StatusCode::OK, Json(json!({"handoff":{"platform":"discord","connectionId":"disc-managed","guildId":"G_MANAGED","guildName":"ManagedGuild","botUserId":"D_BOT_9"}}))),
                "/v1/channels/oauth/ack" => (StatusCode::OK, Json(json!({"ok":true,"acked":true}))),
                _ => (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"}))),
            }
        }))).await;

    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge_url);
    let ctx = test_ctx();

    let s0 = start_oauth(
        &mgr,
        ChannelPlatform::Slack,
        Some("slack-T1MGD001"),
        None,
        None,
        &ctx,
    )
    .await;
    mgr.handle_op(
        BotChannelOp::CompleteOAuth {
            platform: ChannelPlatform::Slack,
            state: s0,
            handoff_code: SecretPlaintext::new("slack-mgd"),
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    mgr.handle_op(
        BotChannelOp::UpdateRouting {
            platform: ChannelPlatform::Slack,
            connection_id: "slack-T1MGD001".into(),
            enabled: Some(true),
            auth_mode: Some(ChannelAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
            channel_scope: Some(ChannelScope::All),
            allowed_scope_ids: None,
            bot_bindings: None,
        },
        ctx.clone(),
    )
    .await
    .unwrap();

    let d0 = start_oauth(
        &mgr,
        ChannelPlatform::Discord,
        Some("disc-managed"),
        None,
        None,
        &ctx,
    )
    .await;
    mgr.handle_op(
        BotChannelOp::CompleteOAuth {
            platform: ChannelPlatform::Discord,
            state: d0,
            handoff_code: SecretPlaintext::new("disc-mgd"),
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    mgr.handle_op(
        BotChannelOp::UpdateRouting {
            platform: ChannelPlatform::Discord,
            connection_id: "disc-managed".into(),
            enabled: Some(true),
            auth_mode: Some(ChannelAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
            channel_scope: Some(ChannelScope::All),
            allowed_scope_ids: None,
            bot_bindings: None,
        },
        ctx.clone(),
    )
    .await
    .unwrap();

    let _ = start_oauth(
        &mgr,
        ChannelPlatform::Telegram,
        Some("tg-ws-bound"),
        Some("goat"),
        None,
        &ctx,
    )
    .await;

    let (sink, mut inbound_rx) = MockSink::new(Some(("jwt-live".into(), "node-live".into())));
    mgr.start(sink);
    tokio::time::timeout(TEST_TIMEOUT, done_rx.recv())
        .await
        .unwrap()
        .unwrap();

    let mut seen = Vec::new();
    for _ in 0..3 {
        let m = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        seen.push((
            m.platform,
            m.connection_id.clone(),
            channel_body(&m).to_owned(),
        ));
    }
    assert!(seen.contains(&(
        ChannelPlatform::Discord,
        "disc-managed".into(),
        "/ask status".into()
    )));
    assert!(seen.contains(&(
        ChannelPlatform::Telegram,
        "tg-ws-bound".into(),
        "hello managed telegram".into()
    )));
    assert!(seen.contains(&(
        ChannelPlatform::Slack,
        "slack-T1MGD001".into(),
        "hello managed slack".into()
    )));

    let mut acked = Vec::new();
    for _ in 0..5 {
        acked.push(
            tokio::time::timeout(TEST_TIMEOUT, ack_rx.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    for id in ["del-tg-bound", "del-disc-1", "del-tg-1", "del-slk-1"] {
        assert!(
            acked.iter().any(|a| a == id),
            "missing delivery_ack for {id}"
        );
    }

    assert!(mgr.telegram().get_connection("tg-evil").unwrap().is_none());
    let (tg_cfg, tg_links) = mgr
        .telegram()
        .get_connection("tg-ws-bound")
        .unwrap()
        .expect("correlated deeplink bound");
    assert_eq!(
        (
            tg_cfg.external_scope_id.as_deref(),
            tg_links.len(),
            tg_links[0].external_user_id.as_str()
        ),
        (Some("777888"), 1, "777001")
    );
    mgr.shutdown().await;
}

async fn setup_managed_outbound_pair(
    mgr: &UnifiedBotChannelsManager,
    sink: Arc<MockSink>,
    ctx: &ChannelOpContext,
    inbound_rx: &mut mpsc::UnboundedReceiver<UnifiedInboundMessage>,
) -> (ThreadId, ThreadId, ThreadId, ThreadId) {
    let s0 = start_oauth(
        mgr,
        ChannelPlatform::Slack,
        Some("slack-T1OUT001"),
        None,
        None,
        ctx,
    )
    .await;
    mgr.handle_op(
        BotChannelOp::CompleteOAuth {
            platform: ChannelPlatform::Slack,
            state: s0,
            handoff_code: SecretPlaintext::new("s-code"),
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    mgr.handle_op(
        BotChannelOp::UpdateRouting {
            platform: ChannelPlatform::Slack,
            connection_id: "slack-T1OUT001".into(),
            enabled: Some(true),
            auth_mode: Some(ChannelAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
            channel_scope: Some(ChannelScope::All),
            allowed_scope_ids: None,
            bot_bindings: None,
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    let d0 = start_oauth(
        mgr,
        ChannelPlatform::Discord,
        Some("disc-out"),
        None,
        None,
        ctx,
    )
    .await;
    mgr.handle_op(
        BotChannelOp::CompleteOAuth {
            platform: ChannelPlatform::Discord,
            state: d0,
            handoff_code: SecretPlaintext::new("d-code"),
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    mgr.handle_op(
        BotChannelOp::UpdateRouting {
            platform: ChannelPlatform::Discord,
            connection_id: "disc-out".into(),
            enabled: Some(true),
            auth_mode: Some(ChannelAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
            channel_scope: Some(ChannelScope::All),
            allowed_scope_ids: None,
            bot_bindings: None,
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    let t0 = start_oauth(
        mgr,
        ChannelPlatform::Telegram,
        Some("tg-out"),
        None,
        None,
        ctx,
    )
    .await;
    mgr.handle_op(
        BotChannelOp::CompleteOAuth {
            platform: ChannelPlatform::Telegram,
            state: t0,
            handoff_code: SecretPlaintext::new("t-code"),
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    mgr.start(sink);
    let (mut d_tid, mut tg_gen_tid, mut tg_top_tid, mut s_tid) = (None, None, None, None);
    for _ in 0..4 {
        let m = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let tid = ThreadId::new(m.suggested_thread_id.clone());
        match (m.platform, channel_body(&m)) {
            (ChannelPlatform::Sidecar, _) => unreachable!("no sidecar traffic in this test"),
            (ChannelPlatform::Discord, _) => d_tid = Some(tid),
            (ChannelPlatform::Telegram, "general") => tg_gen_tid = Some(tid),
            (ChannelPlatform::Telegram, _) => tg_top_tid = Some(tid),
            (ChannelPlatform::Slack, _) => s_tid = Some(tid),
        }
    }
    (
        d_tid.unwrap(),
        tg_gen_tid.unwrap(),
        tg_top_tid.unwrap(),
        s_tid.unwrap(),
    )
}

fn managed_outbound_ws_frames() -> [Value; 5] {
    [
        json!({"type":"connected","expiresAt":1_900_000_000u64}),
        json!({"type":"inbound_event","deliveryId":"o-d","event":{"platform":"discord","kind":"interaction","externalScopeId":"G_OUT","connectionId":"disc-out","channelId":"CH_OUT","interactionId":"int-out","senderId":"U1","text":"hi","dedupKey":"d:out:1"}}),
        json!({"type":"inbound_event","deliveryId":"o-t1","event":{"platform":"telegram","kind":"message","externalScopeId":"777888","connectionId":"tg-out","channelId":"777888","threadId":"1","messageId":"m1","senderId":"55001","text":"general","dedupKey":"telegram:update:701"}}),
        json!({"type":"inbound_event","deliveryId":"o-t2","event":{"platform":"telegram","kind":"message","externalScopeId":"777888","connectionId":"tg-out","channelId":"777888","threadId":"42","messageId":"m2","senderId":"55001","text":"topic","dedupKey":"telegram:update:702"}}),
        json!({"type":"inbound_event","deliveryId":"o-s","event":{"platform":"slack","kind":"message","externalScopeId":"T1OUT001","connectionId":"slack-T1OUT001","channelId":"C1OUT001","threadId":"1700.1","messageId":"1700.2","senderId":"U1","text":"hi","dedupKey":"slack:event:EvOut1"}}),
    ]
}

fn managed_outbound_oauth_response(path: &str, b: &Value) -> Option<(StatusCode, Json<Value>)> {
    match path {
        "/v1/channels/slack/oauth/init" => Some((
            StatusCode::OK,
            Json(
                json!({"authorizeUrl":"https://slack.com/o","stateJti":"jti-mock","expiresAt":1_900_000_000u64}),
            ),
        )),
        "/v1/channels/discord/oauth/init" => Some((
            StatusCode::OK,
            Json(
                json!({"authorizeUrl":"https://discord.com/o","stateJti":"jti-mock","expiresAt":1_900_000_000u64}),
            ),
        )),
        "/v1/channels/telegram/deeplink/start" => Some((
            StatusCode::OK,
            Json(
                json!({"deepLinkUrl":"https://t.me/GoatBot?start=nonce-out","nonce":"nonce-out","expiresAt":1_900_000_000u64}),
            ),
        )),
        "/v1/channels/oauth/redeem" if b["platform"] == "slack" => Some((
            StatusCode::OK,
            Json(
                json!({"handoff":{"platform":"slack","connectionId":"slack-T1OUT001","teamId":"T1OUT001","teamName":"Out","botUserId":"U1BOT","botToken":"xoxb-OUT-CANARY","expiresIn":3600,"scope":"chat:write"}}),
            ),
        )),
        "/v1/channels/oauth/redeem" if b["platform"] == "discord" => Some((
            StatusCode::OK,
            Json(
                json!({"handoff":{"platform":"discord","connectionId":"disc-out","guildId":"G_OUT","guildName":"OutGuild","botUserId":"D1"}}),
            ),
        )),
        "/v1/channels/oauth/redeem"
            if b["platform"] == "telegram" && b["hostState"] == "nonce-out" =>
        {
            Some((
                StatusCode::OK,
                Json(
                    json!({"handoff":{"platform":"telegram","connectionId":"tg-out","chatId":"777888","telegramUserId":"55001","chatTitle":"Ops","botId":"777","botUsername":"GoatBot"}}),
                ),
            ))
        }
        "/v1/channels/oauth/ack" => Some((StatusCode::OK, Json(json!({"ok":true,"acked":true})))),
        _ => None,
    }
}

#[tokio::test]
async fn managed_outbound_envelopes_match_bridge_contract_and_auto_recover_from_429() {
    let dir = tempfile::tempdir().unwrap();
    let (fail_disc, fail_tg, fail_slk) = (
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(true)),
    );
    let ((d_tx, mut d_rx), (t_tx, mut t_rx), (s_tx, mut s_rx)) = (
        mpsc::unbounded_channel::<(bool, Value)>(),
        mpsc::unbounded_channel::<(bool, Value)>(),
        mpsc::unbounded_channel::<(bool, Value)>(),
    );
    let (fd, ft, fs) = (fail_disc.clone(), fail_tg.clone(), fail_slk.clone());
    let bridge_url = spawn_router(Router::new()
        .route("/v1/host/connect", get(|ws: WebSocketUpgrade| async move {
            ws.on_upgrade(|mut s| async move {
                for f in managed_outbound_ws_frames() { let _ = s.send(AxumMsg::Text(f.to_string().into())).await; }
                while let Some(Ok(_)) = s.next().await {}
            })
        }))
        .fallback(post(move |uri: Uri, Json(b): Json<Value>| {
            let (fd, ft, d_tx, t_tx) = (fd.clone(), ft.clone(), d_tx.clone(), t_tx.clone());
            async move {
                if let Some(resp) = managed_outbound_oauth_response(uri.path(), &b) { return resp; }
                match uri.path() {
                    "/v1/channels/discord/send" => {
                        let valid = b["guildId"].as_str() == Some("G_OUT") && b["channelId"].as_str() == Some("CH_OUT") && !b["content"].as_str().unwrap_or("").is_empty();
                        if !valid { return (StatusCode::BAD_REQUEST, Json(json!({"error":"missing_target","message":"guildId, channelId, content required"}))); }
                        let fail = fd.swap(false, Ordering::SeqCst);
                        let _ = d_tx.send((!fail, b));
                        if fail { (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error":"rate_limited","message":"slow down"}))) }
                        else { (StatusCode::OK, Json(json!({"ok":true,"messageId":"dm-1"}))) }
                    }
                    "/v1/channels/telegram/send" => {
                        let p = &b["payload"];
                        let bad_general = p.get("message_thread_id").and_then(Value::as_i64) == Some(1);
                        let valid = b["chatId"].as_str() == Some("777888") && b["method"].as_str() == Some("sendMessage")
                            && p["chat_id"].as_str() == Some("777888") && p["parse_mode"].as_str() == Some("HTML")
                            && !p["text"].as_str().unwrap_or("").is_empty() && !bad_general;
                        if !valid { return (StatusCode::BAD_REQUEST, Json(json!({"error":"invalid_telegram_envelope"}))); }
                        let fail = ft.swap(false, Ordering::SeqCst);
                        let _ = t_tx.send((!fail, b));
                        if fail { (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error":"rate_limited","message":"retry later"}))) }
                        else { (StatusCode::OK, Json(json!({"ok":true,"messageId":"901"}))) }
                    }
                    _ => (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"}))),
                }
            }
        }))).await;
    let slack_url = spawn_router(Router::new().route(
        "/chat.postMessage",
        post(move |hdr: HeaderMap, Json(b): Json<Value>| {
            let (fs, s_tx) = (fs.clone(), s_tx.clone());
            async move {
                assert_eq!(
                    hdr.get("authorization").and_then(|v| v.to_str().ok()),
                    Some("Bearer xoxb-OUT-CANARY")
                );
                let fail = fs.swap(false, Ordering::SeqCst);
                let _ = s_tx.send((!fail, b));
                if fail {
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        Json(json!({"ok":false,"error":"ratelimited"})),
                    )
                } else {
                    (StatusCode::OK, Json(json!({"ok":true,"ts":"1700.99"})))
                }
            }
        }),
    ))
    .await;

    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge_url)
        .with_slack_api_base(slack_url)
        .with_outbox_flush_interval(Duration::from_millis(20));
    let (sink, mut inbound_rx) = MockSink::new(Some(("jwt-live".into(), "node-live".into())));
    let (d_tid, tg_gen_tid, tg_top_tid, s_tid) =
        setup_managed_outbound_pair(&mgr, sink.clone(), &test_ctx(), &mut inbound_rx).await;

    // Emit final replies once on each platform -> first attempt hits 429; ZERO extra card updates are sent.
    sink.emit_bot_reply(
        &d_tid,
        10,
        "hello @everyone **discord** [build](goat-thread://v1/x)",
    );
    sink.emit_bot_reply(&tg_gen_tid, 20, "**bold** general");
    sink.emit_bot_reply(&s_tid, 30, "hello slack");
    assert!(
        !tokio::time::timeout(TEST_TIMEOUT, d_rx.recv())
            .await
            .unwrap()
            .unwrap()
            .0
    );
    assert!(
        !tokio::time::timeout(TEST_TIMEOUT, t_rx.recv())
            .await
            .unwrap()
            .unwrap()
            .0
    );
    assert!(
        !tokio::time::timeout(TEST_TIMEOUT, s_rx.recv())
            .await
            .unwrap()
            .unwrap()
            .0
    );

    // notified_seq advanced immediately upon durable SQLite outbox enqueue.
    assert_eq!(
        mgr.discord()
            .store()
            .get_conversation_by_thread(d_tid.as_str())
            .unwrap()
            .unwrap()
            .notified_seq,
        10
    );
    assert_eq!(
        mgr.telegram()
            .store()
            .get_conversation_by_thread(tg_gen_tid.as_str())
            .unwrap()
            .unwrap()
            .notified_seq,
        20
    );

    // Periodic outbox flusher automatically retries and delivers all 3 with ZERO additional updates_tx events.
    let (ok_d, body_d) = tokio::time::timeout(TEST_TIMEOUT, d_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(ok_d && body_d["guildId"] == "G_OUT" && body_d["channelId"] == "CH_OUT");
    assert_eq!(
        body_d["content"],
        "hello @\u{200b}everyone **discord** build"
    );

    let (ok_t1, gen_b) = tokio::time::timeout(TEST_TIMEOUT, t_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(ok_t1);
    assert_eq!(
        (
            gen_b["chatId"].as_str(),
            gen_b["method"].as_str(),
            gen_b["payload"]["parse_mode"].as_str()
        ),
        (Some("777888"), Some("sendMessage"), Some("HTML"))
    );
    assert!(
        gen_b["payload"]["text"]
            .as_str()
            .unwrap()
            .contains("<b>bold</b>")
            && gen_b["payload"].get("message_thread_id").is_none()
    );

    let (ok_s, body_s) = tokio::time::timeout(TEST_TIMEOUT, s_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        ok_s && body_s["channel"] == "C1OUT001"
            && body_s["text"] == "hello slack"
            && body_s["thread_ts"] == "1700.1"
    );

    // Verify forum-topic Telegram reply includes message_thread_id = 42.
    sink.emit_bot_reply(&tg_top_tid, 25, "topic reply");
    let (ok_t2, top_b) = tokio::time::timeout(TEST_TIMEOUT, t_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(ok_t2 && top_b["payload"]["message_thread_id"] == 42);

    // Wait one flush tick after responses so final mark_delivered writes are persisted, then verify SQLite rows.
    let mut ticks = mgr.supervisor().subscribe_managed_flush_ticks();
    tokio::time::timeout(TEST_TIMEOUT, ticks.changed())
        .await
        .unwrap()
        .unwrap();
    let d_rows = mgr.discord().store().list_outbox("disc-out").unwrap();
    assert_eq!(
        (d_rows.len(), d_rows[0].status, d_rows[0].attempts),
        (1, DiscordOutboxStatus::Delivered, 2)
    );
    let t_rows = mgr.telegram().store().list_outbox("tg-out").unwrap();
    assert_eq!(
        (
            t_rows.len(),
            t_rows[0].status,
            t_rows[0].attempts,
            t_rows[1].status
        ),
        (
            2,
            TelegramOutboxStatus::Delivered,
            2,
            TelegramOutboxStatus::Delivered
        )
    );
    let s_rows = mgr
        .slack()
        .outbox()
        .list_by_connection("slack-T1OUT001")
        .unwrap();
    assert_eq!(
        (s_rows.len(), s_rows[0].status, s_rows[0].attempts),
        (1, SlackOutboxStatus::Delivered, 2)
    );
    mgr.shutdown().await;
}

#[tokio::test]
async fn managed_outbox_partial_chunk_ambiguous_500_never_replays_delivered_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let (d_c1, d_c2) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (t_c1, t_c2) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (s_c1, s_c2) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let ((d_tx, mut d_rx), (t_tx, mut t_rx), (s_tx, mut s_rx)) = (
        mpsc::unbounded_channel::<String>(),
        mpsc::unbounded_channel::<String>(),
        mpsc::unbounded_channel::<String>(),
    );
    let ((dc1, dc2), (tc1, tc2), (sc1, sc2)) = (
        (d_c1.clone(), d_c2.clone()),
        (t_c1.clone(), t_c2.clone()),
        (s_c1.clone(), s_c2.clone()),
    );
    let bridge_url = spawn_router(
        Router::new()
            .route(
                "/v1/host/connect",
                get(|ws: WebSocketUpgrade| async move {
                    ws.on_upgrade(|mut s| async move {
                        for f in managed_outbound_ws_frames() {
                            let _ = s.send(AxumMsg::Text(f.to_string().into())).await;
                        }
                        while let Some(Ok(_)) = s.next().await {}
                    })
                }),
            )
            .fallback(post(move |uri: Uri, Json(b): Json<Value>| {
                let (dc1, dc2, tc1, tc2, d_tx, t_tx) = (
                    dc1.clone(),
                    dc2.clone(),
                    tc1.clone(),
                    tc2.clone(),
                    d_tx.clone(),
                    t_tx.clone(),
                );
                async move {
                    if let Some(resp) = managed_outbound_oauth_response(uri.path(), &b) {
                        return resp;
                    }
                    match uri.path() {
                        "/v1/channels/discord/send" => {
                            // Ignore typing of the active turn.
                            if b["action"] == "typing" {
                                return (StatusCode::OK, Json(json!({"ok":true})));
                            }
                            let content = b["content"].as_str().unwrap_or("");
                            if content.contains("CHUNK_ONE") {
                                dc1.fetch_add(1, Ordering::SeqCst);
                                let _ = d_tx.send("chunk1".into());
                                (StatusCode::OK, Json(json!({"ok":true,"messageId":"dm-c1"})))
                            } else if content.contains("CHUNK_TWO") {
                                dc2.fetch_add(1, Ordering::SeqCst);
                                let _ = d_tx.send("chunk2".into());
                                (
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    Json(
                                        json!({"error":"discord_500","message":"unknown outcome"}),
                                    ),
                                )
                            } else {
                                let _ = d_tx.send("followup".into());
                                (StatusCode::OK, Json(json!({"ok":true,"messageId":"dm-f"})))
                            }
                        }
                        "/v1/channels/telegram/send" => {
                            // Ignore active-turn typing (`sendChatAction`) and inline Stop status control calls.
                            if b["method"].as_str() != Some("sendMessage")
                                || b["payload"].get("reply_markup").is_some()
                            {
                                return (
                                    StatusCode::OK,
                                    Json(json!({"ok":true,"messageId":"100"})),
                                );
                            }
                            let text = b["payload"]["text"].as_str().unwrap_or("");
                            if text.contains("CHUNK_ONE") {
                                tc1.fetch_add(1, Ordering::SeqCst);
                                let _ = t_tx.send("chunk1".into());
                                (StatusCode::OK, Json(json!({"ok":true,"messageId":"101"})))
                            } else if text.contains("CHUNK_TWO") {
                                tc2.fetch_add(1, Ordering::SeqCst);
                                let _ = t_tx.send("chunk2".into());
                                (
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    Json(
                                        json!({"error":"telegram_500","message":"unknown outcome"}),
                                    ),
                                )
                            } else {
                                let _ = t_tx.send("followup".into());
                                (StatusCode::OK, Json(json!({"ok":true,"messageId":"102"})))
                            }
                        }
                        _ => (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"}))),
                    }
                }
            })),
    )
    .await;
    let slack_url = spawn_router(Router::new().route(
        "/chat.postMessage",
        post(move |Json(b): Json<Value>| {
            let (sc1, sc2, s_tx) = (sc1.clone(), sc2.clone(), s_tx.clone());
            async move {
                let text = b["text"].as_str().unwrap_or("");
                if text.contains("CHUNK_ONE") {
                    sc1.fetch_add(1, Ordering::SeqCst);
                    let _ = s_tx.send("chunk1".into());
                    (StatusCode::OK, Json(json!({"ok":true,"ts":"1700.11"})))
                } else if text.contains("CHUNK_TWO") {
                    sc2.fetch_add(1, Ordering::SeqCst);
                    let _ = s_tx.send("chunk2".into());
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"ok":false,"error":"internal_error"})),
                    )
                } else {
                    let _ = s_tx.send("followup".into());
                    (StatusCode::OK, Json(json!({"ok":true,"ts":"1700.12"})))
                }
            }
        }),
    ))
    .await;

    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge_url)
        .with_slack_api_base(slack_url)
        .with_outbox_flush_interval(Duration::from_millis(20));
    let (sink, mut inbound_rx) = MockSink::new(Some(("jwt-live".into(), "node-live".into())));
    let (d_tid, tg_gen_tid, _, s_tid) =
        setup_managed_outbound_pair(&mgr, sink.clone(), &test_ctx(), &mut inbound_rx).await;

    // Emit 2-chunk replies on Discord (>2000 chars), Telegram (>3900 chars), and Slack (>3500 UTF-16 units).
    sink.emit_bot_reply(
        &d_tid,
        10,
        format!(
            "CHUNK_ONE {}\n\nCHUNK_TWO {}",
            "a".repeat(1500),
            "b".repeat(1500)
        ),
    );
    sink.emit_bot_reply(
        &tg_gen_tid,
        20,
        format!(
            "CHUNK_ONE {}\n\nCHUNK_TWO {}",
            "a".repeat(2500),
            "b".repeat(2500)
        ),
    );
    sink.emit_bot_reply(
        &s_tid,
        30,
        format!(
            "CHUNK_ONE {}\n\nCHUNK_TWO {}",
            "a".repeat(2500),
            "b".repeat(2500)
        ),
    );

    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, d_rx.recv())
            .await
            .unwrap()
            .unwrap(),
        "chunk1"
    );
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, d_rx.recv())
            .await
            .unwrap()
            .unwrap(),
        "chunk2"
    );
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, t_rx.recv())
            .await
            .unwrap()
            .unwrap(),
        "chunk1"
    );
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, t_rx.recv())
            .await
            .unwrap()
            .unwrap(),
        "chunk2"
    );
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, s_rx.recv())
            .await
            .unwrap()
            .unwrap(),
        "chunk1"
    );
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, s_rx.recv())
            .await
            .unwrap()
            .unwrap(),
        "chunk2"
    );

    // Wait for 3 subsequent periodic flush ticks (event-driven, zero sleep) + deliver a follow-up reply.
    let mut ticks = mgr.supervisor().subscribe_managed_flush_ticks();
    for _ in 0..3 {
        tokio::time::timeout(TEST_TIMEOUT, ticks.changed())
            .await
            .unwrap()
            .unwrap();
    }
    sink.emit_bot_reply(&d_tid, 11, "after ambiguous");
    sink.emit_bot_reply(&tg_gen_tid, 21, "after ambiguous");
    sink.emit_bot_reply(&s_tid, 31, "after ambiguous");
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, d_rx.recv())
            .await
            .unwrap()
            .unwrap(),
        "followup"
    );
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, t_rx.recv())
            .await
            .unwrap()
            .unwrap(),
        "followup"
    );
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, s_rx.recv())
            .await
            .unwrap()
            .unwrap(),
        "followup"
    );
    tokio::time::timeout(TEST_TIMEOUT, ticks.changed())
        .await
        .unwrap()
        .unwrap();

    // Chunk 1 was NEVER replayed and Chunk 2 stayed Ambiguous (NEVER retried) across ticks.
    assert_eq!(
        (d_c1.load(Ordering::SeqCst), d_c2.load(Ordering::SeqCst)),
        (1, 1)
    );
    assert_eq!(
        (t_c1.load(Ordering::SeqCst), t_c2.load(Ordering::SeqCst)),
        (1, 1)
    );
    assert_eq!(
        (s_c1.load(Ordering::SeqCst), s_c2.load(Ordering::SeqCst)),
        (1, 1)
    );

    let d_rows = mgr.discord().store().list_outbox("disc-out").unwrap();
    assert_eq!(
        d_rows
            .iter()
            .map(|r| (r.status, r.attempts))
            .collect::<Vec<_>>(),
        vec![
            (DiscordOutboxStatus::Delivered, 1),
            (DiscordOutboxStatus::Ambiguous, 1),
            (DiscordOutboxStatus::Delivered, 1)
        ]
    );
    let t_rows = mgr.telegram().store().list_outbox("tg-out").unwrap();
    assert_eq!(
        t_rows
            .iter()
            .map(|r| (r.status, r.attempts))
            .collect::<Vec<_>>(),
        vec![
            (TelegramOutboxStatus::Delivered, 1),
            (TelegramOutboxStatus::Ambiguous, 1),
            (TelegramOutboxStatus::Delivered, 1)
        ]
    );
    let s_rows = mgr
        .slack()
        .outbox()
        .list_by_connection("slack-T1OUT001")
        .unwrap();
    assert_eq!(
        s_rows
            .iter()
            .map(|r| (r.status, r.attempts))
            .collect::<Vec<_>>(),
        vec![
            (SlackOutboxStatus::Delivered, 1),
            (SlackOutboxStatus::Ambiguous, 1),
            (SlackOutboxStatus::Delivered, 1)
        ]
    );
    mgr.shutdown().await;
}

#[tokio::test]
async fn inbound_attachments_wired_across_discord_telegram_byob_managed_and_slack() {
    let dir = tempfile::tempdir().unwrap();
    let gw_ws = spawn_router(Router::new().route("/", get(|ws: WebSocketUpgrade| async move {
        ws.on_upgrade(|mut s| async move {
            let _ = s.send(AxumMsg::Text(json!({"op": 10, "d": {"heartbeat_interval": 45_000}}).to_string().into())).await;
            while let Some(Ok(AxumMsg::Text(txt))) = s.next().await {
                if serde_json::from_str::<Value>(&txt).ok().and_then(|v| v["op"].as_u64()) == Some(2) {
                    let ready = json!({"op":0,"s":1,"t":"READY","d":{"session_id":"s1","resume_gateway_url":"","user":{"id":"9001","username":"GoatDiscord"}}});
                    let msg = json!({"op":0,"s":2,"t":"MESSAGE_CREATE","d":{"id":"msg-att","guild_id":"G100","channel_id":"CH200","author":{"id":"U777","username":"alice","bot":false},"content":"see spec","attachments":[{"id":"att-d1","filename":"spec.png","url":"https://cdn.discordapp.com/attachments/1/2/spec.png?ex=1","content_type":"image/png","size":2048}]}});
                    let _ = s.send(AxumMsg::Text(ready.to_string().into())).await;
                    let _ = s.send(AxumMsg::Text(msg.to_string().into())).await;
                }
            }
        })
    }))).await.replacen("http://", "ws://", 1);

    let tg_once = Arc::new(AtomicBool::new(false));
    let tg_url = spawn_router(Router::new().fallback(any(move |uri: Uri, body: String| {
        let tg_once = tg_once.clone();
        async move {
            let p = uri.path();
            if p.ends_with("/getMe") { Json(json!({"ok":true,"result":{"id":777,"is_bot":true,"first_name":"TG","username":"GoatTgBot"}})) }
            else if p.ends_with("/getUpdates") && !tg_once.swap(true, Ordering::SeqCst) {
                Json(json!({"ok":true,"result":[{"update_id":801,"message":{"message_id":90,"chat":{"id":444555,"type":"private"},"from":{"id":444555,"is_bot":false,"first_name":"Bob"},"date":1700000000,"caption":"byob files","document":{"file_id":"doc-1","file_name":"report.pdf","mime_type":"application/pdf","file_size":4096},"photo":[{"file_id":"ph-2","width":100,"height":100,"file_size":1024}]}}]}))
            } else if p.ends_with("/getFile") {
                let fid = serde_json::from_str::<Value>(&body).ok().and_then(|v| v["file_id"].as_str().map(str::to_owned)).unwrap_or_default();
                let fpath = if fid == "doc-1" { "documents/report.pdf" } else { "photos/p.jpg" };
                Json(json!({"ok":true,"result":{"file_id":fid,"file_size":4096,"file_path":fpath}}))
            } else if p.ends_with("/getUpdates") { Json(json!({"ok":true,"result":[]})) }
            else { Json(json!({"ok":true,"result":true})) }
        }
    }))).await;

    let bridge_url = spawn_router(Router::new()
        .route("/v1/host/connect", get(|ws: WebSocketUpgrade| async move {
            ws.on_upgrade(|mut s| async move {
                let frames = [
                    json!({"type":"connected","expiresAt":1_900_000_000u64}),
                    json!({"type":"inbound_event","deliveryId":"att-d","event":{"platform":"discord","kind":"interaction","externalScopeId":"G_ATT","connectionId":"disc-mgd-att","channelId":"C1","interactionId":"i-att","senderId":"U1","text":"mgd disc","dedupKey":"d:att:1","attachments":[{"id":"da1","fileName":"shot.png","mimeType":"image/png","sizeBytes":512,"directUrl":"https://cdn.discordapp.com/attachments/1/2/shot.png"}]}}),
                    json!({"type":"inbound_event","deliveryId":"att-t","event":{"platform":"telegram","kind":"message","externalScopeId":"888999","connectionId":"tg-mgd-att","channelId":"888999","messageId":"m-att","senderId":"55001","text":"mgd tg","dedupKey":"telegram:update:991","attachments":[{"fileId":"tg-f1","fileName":"invoice.pdf","mimeType":"application/pdf","sizeBytes":4096,"managedDownloadUnsupported":true}]}}),
                    json!({"type":"inbound_event","deliveryId":"att-s","event":{"platform":"slack","kind":"message","externalScopeId":"T1ATT001","connectionId":"slack-T1ATT001","channelId":"C1ATT","messageId":"1700.5","senderId":"U1","text":"mgd slack","dedupKey":"slack:event:EvAtt1","attachments":[{"id":"F1","fileName":"arch.png","mimeType":"image/png","sizeBytes":1024,"directUrl":"https://files.slack.com/files-pri/T1ATT001-F1/arch.png"}]}}),
                ];
                for f in frames { let _ = s.send(AxumMsg::Text(f.to_string().into())).await; }
                while let Some(Ok(_)) = s.next().await {}
            })
        }))
        .fallback(post(|uri: Uri, Json(b): Json<Value>| async move {
            match uri.path() {
                "/v1/channels/slack/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://slack.com/o","stateJti":"jti-mock","expiresAt":1_900_000_000u64}))),
                "/v1/channels/discord/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://discord.com/o","stateJti":"jti-mock","expiresAt":1_900_000_000u64}))),
                "/v1/channels/telegram/deeplink/start" => (StatusCode::OK, Json(json!({"deepLinkUrl":"https://t.me/GoatBot?start=nonce-att","nonce":"nonce-att","expiresAt":1_900_000_000u64}))),
                "/v1/channels/oauth/redeem" if b["platform"] == "slack" => (StatusCode::OK, Json(json!({"handoff":{"platform":"slack","connectionId":"slack-T1ATT001","teamId":"T1ATT001","teamName":"Att","botUserId":"U1BOT","botToken":"xoxb-ATT-CANARY","expiresIn":3600,"scope":"files:read"}}))),
                "/v1/channels/oauth/redeem" if b["platform"] == "discord" => (StatusCode::OK, Json(json!({"handoff":{"platform":"discord","connectionId":"disc-mgd-att","guildId":"G_ATT","guildName":"AttG","botUserId":"D1"}}))),
                "/v1/channels/oauth/redeem" if b["platform"] == "telegram" && b["hostState"] == "nonce-att" => (StatusCode::OK, Json(json!({"handoff":{"platform":"telegram","connectionId":"tg-mgd-att","chatId":"888999","telegramUserId":"55001","chatTitle":"Ops","botId":"777","botUsername":"GoatBot"}}))),
                "/v1/channels/oauth/ack" => (StatusCode::OK, Json(json!({"ok":true,"acked":true}))),
                _ => (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"}))),
            }
        }))).await;

    let (d_api, _) = RecordingDiscordApi::new(gw_ws);
    let mgr = build_mgr(dir.path(), d_api, Some(tg_url), &bridge_url)
        .with_telegram_poll_timeout_secs(Some(1));
    let ctx = test_ctx();
    mgr.handle_op(
        BotChannelOp::ConfigureByob {
            platform: ChannelPlatform::Discord,
            connection_id: Some("disc-byob-att".into()),
            enabled: true,
            auth_mode: Some(ChannelAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
            channel_scope: Some(ChannelScope::All),
            allowed_scope_ids: None,
            bot_bindings: None,
            credentials: Some(ChannelCredentialsInput {
                bot_token: Some(SecretPlaintext::new("disc-byob-tok")),
                ..Default::default()
            }),
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    mgr.handle_op(
        BotChannelOp::ConfigureByob {
            platform: ChannelPlatform::Telegram,
            connection_id: Some("tg-byob-att".into()),
            enabled: true,
            auth_mode: Some(ChannelAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
            channel_scope: Some(ChannelScope::All),
            allowed_scope_ids: None,
            bot_bindings: None,
            credentials: Some(ChannelCredentialsInput {
                bot_token: Some(SecretPlaintext::new("123456:TG_BYOB_ATT_CANARY")),
                ..Default::default()
            }),
        },
        ctx.clone(),
    )
    .await
    .unwrap();
    for (p, cid, hc) in [
        (ChannelPlatform::Slack, "slack-T1ATT001", "s1"),
        (ChannelPlatform::Discord, "disc-mgd-att", "d1"),
        (ChannelPlatform::Telegram, "tg-mgd-att", "t1"),
    ] {
        let st = start_oauth(&mgr, p, Some(cid), None, None, &ctx).await;
        mgr.handle_op(
            BotChannelOp::CompleteOAuth {
                platform: p,
                state: st,
                handoff_code: SecretPlaintext::new(hc),
            },
            ctx.clone(),
        )
        .await
        .unwrap();
        if p != ChannelPlatform::Telegram {
            mgr.handle_op(
                BotChannelOp::UpdateRouting {
                    platform: p,
                    connection_id: cid.into(),
                    enabled: Some(true),
                    auth_mode: Some(ChannelAuthMode::Workspace),
                    unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
                    channel_scope: Some(ChannelScope::All),
                    allowed_scope_ids: None,
                    bot_bindings: None,
                },
                ctx.clone(),
            )
            .await
            .unwrap();
        }
    }

    let (sink, mut inbound_rx) = MockSink::new(Some(("jwt-live".into(), "node-live".into())));
    mgr.start(sink);
    let mut got = BTreeMap::new();
    for _ in 0..5 {
        let m = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        got.insert(m.connection_id.clone(), m);
    }

    let db = &got["disc-byob-att"];
    assert_eq!(
        (
            db.attachments.len(),
            db.attachments[0].channel_kind.as_str(),
            db.attachments[0].external_id.as_str()
        ),
        (1, "discord", "att-d1")
    );
    assert!(db.auth_header_value.is_none());

    let dm = &got["disc-mgd-att"];
    assert_eq!(
        (
            dm.attachments.len(),
            dm.attachments[0].channel_kind.as_str(),
            dm.attachments[0].download_url.as_str()
        ),
        (
            1,
            "discord",
            "https://cdn.discordapp.com/attachments/1/2/shot.png"
        )
    );
    assert!(dm.auth_header_value.is_none());

    let tb = &got["tg-byob-att"];
    assert_eq!(tb.attachments.len(), 2);
    assert!(
        tb.attachments[0]
            .download_url
            .ends_with("/file/bot123456:TG_BYOB_ATT_CANARY/documents/report.pdf")
    );
    assert!(
        tb.attachments[1]
            .download_url
            .ends_with("/file/bot123456:TG_BYOB_ATT_CANARY/photos/p.jpg")
    );
    assert!(tb.auth_header_value.is_none());

    let tm = &got["tg-mgd-att"];
    assert!(tm.attachments.is_empty() && tm.auth_header_value.is_none());
    assert!(
        tm.text.contains("Attachment unavailable: invoice.pdf")
            && !tm.text.contains("TG_BYOB_ATT_CANARY")
    );

    let sm = &got["slack-T1ATT001"];
    assert_eq!(
        (
            sm.attachments.len(),
            sm.attachments[0].channel_kind.as_str(),
            sm.auth_header_value.as_deref()
        ),
        (1, "slack", Some("xoxb-ATT-CANARY"))
    );
    assert!(!format!("{sm:?}").contains("xoxb-ATT-CANARY"));
    mgr.shutdown().await;
}

#[tokio::test]
async fn pending_oauth_store_fails_closed_on_storage_corrupt_and_recovers_ws_and_manual_complete_across_db_fault_and_restart()
 {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    // 1) Fail-closed storage: corrupt file rejects open(), 0o600 mode at open, write/rename failure rejects issue() without mutating memory.
    let sdir = tempfile::tempdir().unwrap();
    let corrupt_path = sdir.path().join("corrupt.json");
    std::fs::write(&corrupt_path, b"{not-valid-json").unwrap();
    assert!(matches!(
        PendingChannelOAuthStore::open(corrupt_path),
        Err(BridgeError::Storage(_))
    ));

    let ok_path = sdir.path().join("ok/pending_oauth.json");
    let store = PendingChannelOAuthStore::open(ok_path.clone()).unwrap();
    let issued = store
        .issue(ChannelPlatform::Telegram, "tg-s1", None, "desktop", false)
        .unwrap();
    store
        .attach_bridge_nonce(&issued.state, "nonce-s1")
        .unwrap();
    #[cfg(unix)]
    assert_eq!(
        std::fs::metadata(&ok_path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // Block atomic rename by placing a non-empty directory at target path -> issue() MUST fail closed and leave len() unchanged.
    let blocked = sdir.path().join("blocked_target");
    std::fs::create_dir_all(blocked.join("child")).unwrap();
    let ro_store = PendingChannelOAuthStore::new(16, 60_000);
    assert_eq!(ro_store.len(), 0);
    // Construct a persisted store whose rename target is a directory so rename fails deterministically on all OSes.
    let bad_path = sdir.path().join("bad_parent_file/pending.json");
    std::fs::write(sdir.path().join("bad_parent_file"), b"not-a-dir").unwrap();
    let bad_store =
        PendingChannelOAuthStore::open(sdir.path().join("clean_dir/pending.json")).unwrap();
    std::fs::create_dir_all(sdir.path().join("clean_dir/pending.json/nonempty")).unwrap();
    assert!(matches!(
        bad_store.issue(ChannelPlatform::Telegram, "tg-fail", None, "desktop", false),
        Err(BridgeError::Storage(_))
    ));
    assert_eq!(bad_store.len(), 0);
    assert!(matches!(
        PendingChannelOAuthStore::open(bad_path),
        Err(BridgeError::Storage(_))
    ));

    // 2) Exact same redelivered telegram_deeplink_bound frame across real SQLite DB write fault + real manager restart.
    let dir = tempfile::tempdir().unwrap();
    let persist_path = dir.path().join("channels/pending_oauth.json");
    {
        let st = PendingChannelOAuthStore::open(persist_path.clone()).unwrap();
        let p = st
            .issue(
                ChannelPlatform::Telegram,
                "tg-persist",
                None,
                "desktop",
                false,
            )
            .unwrap();
        st.attach_bridge_nonce(&p.state, "tg-nonce-same").unwrap();
    }
    let open_mgr_at = |root: &std::path::Path, base: &str| {
        let (sd, td) = (root.join("channels/slack"), root.join("channels/telegram"));
        UnifiedBotChannelsManager::with_parts(
            Arc::new(
                SlackChannelManager::open_at(
                    &sd,
                    sd.join("secrets"),
                    Arc::new(InMemoryControlLeaseBackend::new()),
                )
                .unwrap(),
            ),
            Arc::new(SlackOAuthTokenStore::open(sd.join("secrets")).unwrap()),
            Arc::new(
                DiscordChannelManager::open_at(
                    root,
                    root.join("channels/discord/secrets"),
                    Arc::new(DiscordRestClient::new().unwrap()),
                    Arc::new(InMemoryDiscordLeaseBackend::new()),
                )
                .unwrap(),
            ),
            Arc::new(
                TelegramChannelManager::open_at(
                    &td,
                    td.join("secrets"),
                    Arc::new(InMemoryControlLeaseBackend::new()),
                )
                .unwrap(),
            ),
            Arc::new(
                PendingChannelOAuthStore::open(root.join("channels/pending_oauth.json")).unwrap(),
            ),
            BridgeHttpClient::new(BridgeClientConfig::from_base_url(base).unwrap()).unwrap(),
            root.to_path_buf(),
        )
    };
    let same_frame = json!({
        "type": "telegram_deeplink_bound", "deliveryId": "del-same-1",
        "connectionId": "tg-persist", "nonce": "tg-nonce-same",
        "chatId": "556677", "telegramUserId": "556677", "chatTitle": "Persisted Chat", "botUsername": "trygoat_ai_bot"
    }).to_string();
    let (ack_tx, mut ack_rx) = mpsc::unbounded_channel::<String>();
    let (sent_tx, mut sent_rx) = mpsc::unbounded_channel::<()>();
    let ws_app = Router::new().route(
        "/v1/host/connect",
        get({
            let (same_frame, ack_tx, sent_tx) =
                (same_frame.clone(), ack_tx.clone(), sent_tx.clone());
            move |ws: WebSocketUpgrade| {
                let (same_frame, ack_tx, sent_tx) =
                    (same_frame.clone(), ack_tx.clone(), sent_tx.clone());
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        let _ = socket
                            .send(AxumMsg::Text(
                                json!({"type":"connected","expiresAt":9_999_999_999u64})
                                    .to_string()
                                    .into(),
                            ))
                            .await;
                        let _ = socket.send(AxumMsg::Text(same_frame.into())).await;
                        let _ = sent_tx.send(());
                        while let Some(Ok(AxumMsg::Text(t))) = socket.next().await {
                            if let Ok(v) = serde_json::from_str::<Value>(t.as_str())
                                && v.get("type").and_then(Value::as_str) == Some("delivery_ack")
                                && let Some(did) = v.get("deliveryId").and_then(Value::as_str)
                            {
                                let _ = ack_tx.send(did.to_owned());
                            }
                        }
                    })
                }
            }
        }),
    );
    let ws_base = spawn_router(ws_app).await;

    // Trigger a REAL SQLite write fault on telegram state.sqlite before mgr1 receives del-same-1.
    let mgr1 = open_mgr_at(dir.path(), &ws_base);
    let tg_db = dir.path().join("channels/telegram/state.sqlite");
    {
        let fault_conn = rusqlite::Connection::open(&tg_db).unwrap();
        fault_conn.execute_batch("CREATE TRIGGER fail_tg_write BEFORE INSERT ON telegram_connections BEGIN SELECT RAISE(ABORT, 'injected_db_fault'); END;").unwrap();
    }
    let (sink1, _rx1) = MockSink::new(Some(("jwt-r1".into(), "node-r1".into())));
    mgr1.start(sink1);
    tokio::time::timeout(TEST_TIMEOUT, sent_rx.recv())
        .await
        .unwrap()
        .unwrap();
    // Wait briefly for handler to fail on SQLite fault; verify NO delivery_ack arrives and pending survives on disk.
    assert!(
        tokio::time::timeout(Duration::from_millis(150), ack_rx.recv())
            .await
            .is_err()
    );
    mgr1.shutdown().await;
    {
        let fault_conn = rusqlite::Connection::open(&tg_db).unwrap();
        fault_conn
            .execute_batch("DROP TRIGGER fail_tg_write;")
            .unwrap();
    }
    assert_eq!(
        PendingChannelOAuthStore::open(persist_path.clone())
            .unwrap()
            .len(),
        1
    );
    assert!(
        mgr1.telegram()
            .get_connection("tg-persist")
            .unwrap()
            .is_none()
    );

    // Real manager restart: mgr2 reloads pending_oauth.json from disk and receives the EXACT SAME del-same-1 frame.
    let mgr2 = open_mgr_at(dir.path(), &ws_base);
    let (sink2, _rx2) = MockSink::new(Some(("jwt-r2".into(), "node-r2".into())));
    mgr2.start(sink2);
    let acked = tokio::time::timeout(TEST_TIMEOUT, ack_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(acked, "del-same-1");
    let (conn, links) = mgr2
        .telegram()
        .get_connection("tg-persist")
        .unwrap()
        .expect("committed after restart");
    assert_eq!(conn.external_scope_id.as_deref(), Some("556677"));
    assert_eq!(links.len(), 1);
    assert_eq!(
        PendingChannelOAuthStore::open(persist_path).unwrap().len(),
        0
    );
    mgr2.shutdown().await;

    // 3) Two-phase idempotent bridge redeem + durable /ack checkpoint (Slack & Telegram):
    //    (a) Interruption AFTER bridge redeem and BEFORE local durable commit leaves ZERO plaintext Slack tokens in pending_oauth.json,
    //    (b) /ack 503 preserves credential-free committed_ack on disk; retry skips /redeem and completes /ack,
    //    (c) Post-ack lost response / failed local remove_by_state reconciles via idempotent /ack without hitting /redeem (which returns 409)!
    let mdir = tempfile::tempdir().unwrap();
    let fail_first_redeem = Arc::new(AtomicBool::new(true));
    let fail_first_slack_ack = Arc::new(AtomicBool::new(true));
    let tg_acked = Arc::new(AtomicBool::new(false));
    let slack_acked = Arc::new(AtomicBool::new(false));
    let tg_redeem_calls = Arc::new(AtomicUsize::new(0));
    let slack_redeem_calls = Arc::new(AtomicUsize::new(0));
    let bridge_app = Router::new().fallback(post({
        let (fail_first, fail_sl_ack, tg_acked, slack_acked, tg_calls, sl_calls) = (
            fail_first_redeem.clone(), fail_first_slack_ack.clone(), tg_acked.clone(),
            slack_acked.clone(), tg_redeem_calls.clone(), slack_redeem_calls.clone(),
        );
        move |uri: Uri, Json(body): Json<Value>| {
            let (fail_first, fail_sl_ack, tg_acked, slack_acked, tg_calls, sl_calls) = (
                fail_first.clone(), fail_sl_ack.clone(), tg_acked.clone(),
                slack_acked.clone(), tg_calls.clone(), sl_calls.clone(),
            );
            async move {
                match uri.path() {
                    "/v1/channels/slack/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://slack.com/oauth/v2/authorize","stateJti":"jti-mock","expiresAt":1_900_000_000u64}))),
                    "/v1/channels/telegram/deeplink/start" => (StatusCode::OK, Json(json!({"deepLinkUrl":"https://t.me/GoatBot?start=mn1","nonce":"mn1","expiresAt":1_900_000_000u64}))),
                    "/v1/channels/oauth/redeem" => {
                        let plat = body["platform"].as_str().unwrap_or("");
                        if plat == "telegram" {
                            if fail_first.swap(false, Ordering::SeqCst) {
                                return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":"transient"})));
                            }
                            if tg_acked.load(Ordering::SeqCst) {
                                return (StatusCode::CONFLICT, Json(json!({"error":"handoff_replayed"})));
                            }
                            tg_calls.fetch_add(1, Ordering::SeqCst);
                            return (StatusCode::OK, Json(json!({"handoff":{"platform":"telegram","connectionId":"tg-manual","chatId":"889900","telegramUserId":"889900","chatTitle":"Manual Chat","botId":"bot1","botUsername":"trygoat_ai_bot"}})));
                        }
                        if slack_acked.load(Ordering::SeqCst) {
                            return (StatusCode::CONFLICT, Json(json!({"error":"handoff_replayed"})));
                        }
                        sl_calls.fetch_add(1, Ordering::SeqCst);
                        (StatusCode::OK, Json(json!({"handoff":{"platform":"slack","connectionId":"slack-seal","teamId":"T_SEAL_1","teamName":"Sealed","botUserId":"U_SEAL","botToken":"xoxb-NEVER-PLAINTEXT-IN-PENDING","refreshToken":"xoxe-NEVER-PLAINTEXT-IN-PENDING","expiresIn":3600,"scope":"chat:write"}})))
                    }
                    "/v1/channels/oauth/ack" => {
                        match body["platform"].as_str().unwrap_or("") {
                            "telegram" if !tg_acked.swap(true, Ordering::SeqCst) => {
                                return (StatusCode::BAD_GATEWAY, Json(json!({"error":"response_lost_after_ack"})));
                            }
                            "slack" => {
                                if fail_sl_ack.swap(false, Ordering::SeqCst) {
                                    return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error":"ack_503"})));
                                }
                                slack_acked.store(true, Ordering::SeqCst);
                            }
                            _ => {}
                        }
                        (StatusCode::OK, Json(json!({"ok":true,"acked":true})))
                    }
                    _ => (StatusCode::NOT_FOUND, Json(json!({"error":"nf"}))),
                }
            }
        }
    }));
    let b_url = spawn_router(bridge_app).await;
    let m1 = open_mgr_at(mdir.path(), &b_url);
    let ctx = test_ctx();
    let tg_state = start_oauth(
        &m1,
        ChannelPlatform::Telegram,
        Some("tg-manual"),
        None,
        None,
        &ctx,
    )
    .await;
    let sl_state = start_oauth(
        &m1,
        ChannelPlatform::Slack,
        Some("slack-seal"),
        None,
        None,
        &ctx,
    )
    .await;

    // Attempt 1 (Telegram): bridge returns 500 -> fails, pending correlation stays intact on disk.
    assert!(
        m1.handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Telegram,
                state: tg_state.clone(),
                handoff_code: SecretPlaintext::new("hc-tg-1")
            },
            ctx.clone()
        )
        .await
        .is_err()
    );
    assert_eq!(tg_redeem_calls.load(Ordering::SeqCst), 0);

    // Attempt 2 (Telegram & Slack): bridge /redeem SUCCEEDS, then local SQLite write FAILS before durable commit!
    let mtg_db = mdir.path().join("channels/telegram/state.sqlite");
    let msl_db = mdir.path().join("channels/slack/state.sqlite");
    {
        rusqlite::Connection::open(&mtg_db).unwrap().execute_batch("CREATE TRIGGER fail_tg_write BEFORE INSERT ON telegram_connections BEGIN SELECT RAISE(ABORT, 'injected_db_fault'); END;").unwrap();
        rusqlite::Connection::open(&msl_db).unwrap().execute_batch("CREATE TRIGGER fail_sl_write BEFORE INSERT ON slack_connections BEGIN SELECT RAISE(ABORT, 'injected_db_fault'); END;").unwrap();
    }
    assert!(
        m1.handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Telegram,
                state: tg_state.clone(),
                handoff_code: SecretPlaintext::new("hc-tg-1")
            },
            ctx.clone()
        )
        .await
        .is_err()
    );
    assert!(
        m1.handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Slack,
                state: sl_state.clone(),
                handoff_code: SecretPlaintext::new("hc-sl-1")
            },
            ctx.clone()
        )
        .await
        .is_err()
    );
    assert!(
        !tg_acked.load(Ordering::SeqCst) && !slack_acked.load(Ordering::SeqCst),
        "failed commit must never ACK bridge"
    );

    // Security invariant: pending_oauth.json NEVER contains plaintext Slack bot/refresh tokens!
    let pending_raw =
        std::fs::read_to_string(mdir.path().join("channels/pending_oauth.json")).unwrap();
    assert!(
        !pending_raw.contains("xoxb-NEVER-PLAINTEXT-IN-PENDING")
            && !pending_raw.contains("xoxe-NEVER-PLAINTEXT-IN-PENDING")
    );

    {
        rusqlite::Connection::open(&mtg_db)
            .unwrap()
            .execute_batch("DROP TRIGGER fail_tg_write;")
            .unwrap();
        rusqlite::Connection::open(&msl_db)
            .unwrap()
            .execute_batch("DROP TRIGGER fail_sl_write;")
            .unwrap();
    }

    // Attempt 3 (after restart): local commits SUCCEED and persist credential-free committed_ack,
    // THEN Telegram /ack commits on bridge but drops response (502 -> /redeem would now 409!) and Slack /ack returns 503!
    let m2 = open_mgr_at(mdir.path(), &b_url);
    assert!(
        m2.handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Telegram,
                state: tg_state.clone(),
                handoff_code: SecretPlaintext::new("hc-tg-1")
            },
            ctx.clone()
        )
        .await
        .is_err()
    );
    assert!(
        m2.handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Slack,
                state: sl_state.clone(),
                handoff_code: SecretPlaintext::new("hc-sl-1")
            },
            ctx.clone()
        )
        .await
        .is_err()
    );
    assert!(
        tg_acked.load(Ordering::SeqCst),
        "telegram ack committed on bridge before response loss"
    );
    assert!(
        !slack_acked.load(Ordering::SeqCst),
        "slack ack returned 503 before commit"
    );
    let pending_after_ack_err =
        std::fs::read_to_string(mdir.path().join("channels/pending_oauth.json")).unwrap();
    assert!(
        !pending_after_ack_err.contains("xoxb-NEVER-PLAINTEXT-IN-PENDING")
            && !pending_after_ack_err.contains("xoxe-NEVER-PLAINTEXT-IN-PENDING")
    );

    let (tg_redeems_before, sl_redeems_before) = (
        tg_redeem_calls.load(Ordering::SeqCst),
        slack_redeem_calls.load(Ordering::SeqCst),
    );

    // Attempt 4 (after ANOTHER restart): both skip /redeem completely (avoiding 409 on Telegram!),
    // complete idempotent /ack -> 200, clear pending_oauth.json, and return the committed connections!
    let m3 = open_mgr_at(mdir.path(), &b_url);
    let tg_res = m3
        .handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Telegram,
                state: tg_state,
                handoff_code: SecretPlaintext::new("hc-tg-1"),
            },
            ctx.clone(),
        )
        .await
        .unwrap();
    let BotChannelResult::Connection {
        connection,
        linked_users,
    } = tg_res
    else {
        panic!("expected telegram connection")
    };
    assert_eq!(
        (connection.external_scope_id.as_deref(), linked_users.len()),
        (Some("889900"), 1)
    );
    assert_eq!(
        tg_redeem_calls.load(Ordering::SeqCst),
        tg_redeems_before,
        "post-commit ack retry must skip /redeem"
    );

    let sl_res = m3
        .handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Slack,
                state: sl_state,
                handoff_code: SecretPlaintext::new("hc-sl-1"),
            },
            ctx,
        )
        .await
        .unwrap();
    let BotChannelResult::Connection {
        connection: sl_conn,
        ..
    } = sl_res
    else {
        panic!("expected slack connection")
    };
    assert_eq!(sl_conn.external_scope_id.as_deref(), Some("T_SEAL_1"));
    assert!(slack_acked.load(Ordering::SeqCst));
    assert_eq!(
        slack_redeem_calls.load(Ordering::SeqCst),
        sl_redeems_before,
        "post-commit slack ack retry must skip /redeem"
    );
    assert_eq!(
        PendingChannelOAuthStore::open(mdir.path().join("channels/pending_oauth.json"))
            .unwrap()
            .len(),
        0
    );
}

#[tokio::test]
async fn start_oauth_resolves_callback_targets_across_desktop_web_mobile_and_telegram() {
    let seen_targets: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let tg_hits = Arc::new(AtomicUsize::new(0));
    let seen_slack = seen_targets.clone();
    let seen_discord = seen_targets.clone();
    let tg_hits_route = tg_hits.clone();

    let bridge_url = spawn_router(
        Router::new()
            .route(
                "/v1/channels/slack/oauth/init",
                post(move |Json(body): Json<Value>| {
                    let seen = seen_slack.clone();
                    async move {
                        seen.lock().unwrap().push((
                            "slack".into(),
                            body["callbackTarget"].as_str().unwrap_or("").to_owned(),
                        ));
                        Json(json!({
                            "authorizeUrl": "https://slack.com/oauth/v2/authorize?state=s",
                            "stateJti": "jti_slack",
                            "expiresAt": 4102444800_i64
                        }))
                    }
                }),
            )
            .route(
                "/v1/channels/discord/oauth/init",
                post(move |Json(body): Json<Value>| {
                    let seen = seen_discord.clone();
                    async move {
                        seen.lock().unwrap().push((
                            "discord".into(),
                            body["callbackTarget"].as_str().unwrap_or("").to_owned(),
                        ));
                        Json(json!({
                            "authorizeUrl": "https://discord.com/oauth2/authorize?state=d",
                            "stateJti": "jti_discord",
                            "expiresAt": 4102444800_i64
                        }))
                    }
                }),
            )
            .route(
                "/v1/channels/telegram/deeplink/start",
                post(move || {
                    let hits = tg_hits_route.clone();
                    async move {
                        let n = hits.fetch_add(1, Ordering::SeqCst);
                        Json(json!({
                            "deepLinkUrl": format!("https://t.me/trygoat_ai_bot?start=n_{n}"),
                            "nonce": format!("nonce_{n}"),
                            "botUsername": "trygoat_ai_bot",
                            "expiresAt": 4102444800_i64
                        }))
                    }
                }),
            ),
    )
    .await;

    let dir = tempfile::tempdir().unwrap();
    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge_url);
    let ctx = test_ctx(); // local_host_base_url = Some("http://127.0.0.1:4242")

    // Telegram ignores browser/Electron/hosted origins completely and never rejects callback_origin.
    for origin in [
        None,
        Some("null"),
        Some("app://-"),
        Some("file://"),
        Some("https://nightly.app.trygoat.ai"),
        Some("http://127.0.0.1:3875"),
    ] {
        let state = start_oauth(&mgr, ChannelPlatform::Telegram, None, None, origin, &ctx).await;
        assert!(!state.is_empty());
    }
    assert_eq!(tg_hits.load(Ordering::SeqCst), 6);

    // Slack & Discord: Desktop origins fall back to the host loopback base; a page on a non-loopback
    // http(s) origin (hosted web, LAN, anything remote) may be on another device and gets "manual" (#5552).
    let cases: &[(&str, &str)] = &[
        ("null", "http://127.0.0.1:4242/api/channels/oauth/callback"),
        (
            "app://-",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "file://",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2://app",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        ("https://nightly.app.trygoat.ai", "manual"),
        ("https://app.trygoat.ai/", "manual"),
        ("http://192.168.1.20:3773", "manual"),
        ("http://[fd7a:115c::1]:3773", "manual"),
        ("https://evil.example/steal", "manual"),
        // Other spellings of this machine are not remote: the host's own loopback callback.
        (
            "http://127.0.0.2:3875",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "http://[::ffff:127.0.0.1]:3875",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "http://app.localhost:5173",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "http://localhost.:3875",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "https://127.0.0.1:3875",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "http://localhost:80",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2://oauth/callback?evil=1",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "http://127.0.0.1:3875",
            "http://127.0.0.1:3875/api/channels/oauth/callback",
        ),
        (
            "http://localhost:3875",
            "http://127.0.0.1:3875/api/channels/oauth/callback",
        ),
        (
            "http://[::1]:3875",
            "http://[::1]:3875/api/channels/oauth/callback",
        ),
        ("goat2://oauth/callback", "goat2://oauth/callback"),
        ("goat2-dev://oauth/callback", "goat2-dev://oauth/callback"),
        (
            "goat2-preview://oauth/callback",
            "goat2-preview://oauth/callback",
        ),
        (
            "goat2-native://oauth/callback",
            "goat2-native://oauth/callback",
        ),
        (
            "goat2-native-dev://oauth/callback",
            "goat2-native-dev://oauth/callback",
        ),
        (
            "goat2-native://oauth/callback/",
            "goat2-native://oauth/callback",
        ),
        (
            "goat2-native-dev://oauth/callback/",
            "goat2-native-dev://oauth/callback",
        ),
        ("goat2-native://", "goat2-native://oauth/callback"),
        ("goat2-native-dev://", "goat2-native-dev://oauth/callback"),
        // url::Url::parse lowercases RFC 3986 schemes, preserving existing case normalization.
        (
            "GOAT2-NATIVE://oauth/callback",
            "goat2-native://oauth/callback",
        ),
        ("goat://oauth/callback", "goat://oauth/callback"),
        ("goat2://", "goat2://oauth/callback"),
        // Look-alikes and malformed native URLs must be rejected (fall back to loopback base).
        (
            "goat2-native-evil://oauth/callback",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-nativedev://oauth/callback",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-native.dev://oauth/callback",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-native://oauth:8080/callback",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-native-dev://oauth:8080/callback",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-native://oauth/callback?x=1",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-native-dev://oauth/callback?x=1",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-native://user@oauth/callback",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-native://user:pass@oauth/callback",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-native://oauth/callback#frag",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-native://oauth/other",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-native://other/callback",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        (
            "goat2-native-dev://oauth/other",
            "http://127.0.0.1:4242/api/channels/oauth/callback",
        ),
        ("manual", "manual"),
    ];

    for (idx, (input, expected)) in cases.iter().enumerate() {
        let plat = if idx % 2 == 0 {
            ChannelPlatform::Discord
        } else {
            ChannelPlatform::Slack
        };
        let state = start_oauth(&mgr, plat, None, None, Some(input), &ctx).await;
        assert!(!state.is_empty());
        let recorded = seen_targets.lock().unwrap().last().cloned().unwrap();
        assert_eq!(
            recorded.1, *expected,
            "platform={plat:?} input={input:?} produced wrong callbackTarget"
        );
    }

    // Without a loopback local_host_base_url, non-loopback origins fall back to "manual".
    let mut no_base_ctx = test_ctx();
    no_base_ctx.local_host_base_url = None;
    let _ = start_oauth(
        &mgr,
        ChannelPlatform::Discord,
        None,
        None,
        Some("https://nightly.app.trygoat.ai"),
        &no_base_ctx,
    )
    .await;
    assert_eq!(seen_targets.lock().unwrap().last().unwrap().1, "manual");
}

/// A bridge that, like the real one, answers init with a `stateJti` and binds every handoff to the host state its
/// transaction started with: `/v1/channels/oauth/redeem` refuses a handoff presented with another transaction's
/// host state (the bridge's host-state hash check). Transaction n gets `jti-n` and handoff `h-n`.
struct BindingBridge {
    url: String,
    host_states: Arc<Mutex<Vec<String>>>,
    redeemed: Arc<Mutex<Vec<(String, String)>>>,
}

async fn spawn_binding_bridge(on_init: Arc<dyn Fn() + Send + Sync>) -> BindingBridge {
    let host_states: Arc<Mutex<Vec<String>>> = Arc::default();
    let redeemed: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let (hs, rd) = (host_states.clone(), redeemed.clone());
    let app = Router::new().fallback(post(move |uri: Uri, Json(b): Json<Value>| {
        let (hs, rd, on_init) = (hs.clone(), rd.clone(), on_init.clone());
        async move {
            let path = uri.path();
            if path.ends_with("/oauth/init") {
                let n = {
                    let mut g = hs.lock().unwrap();
                    g.push(b["hostState"].as_str().unwrap_or("").to_owned());
                    g.len() - 1
                };
                on_init();
                return (StatusCode::OK, Json(json!({"authorizeUrl":"https://provider.example/authorize","stateJti":format!("jti-{n}"),"expiresAt":1_900_000_000u64})));
            }
            if path == "/v1/channels/oauth/redeem" {
                let code = b["handoffCode"].as_str().unwrap_or("").to_owned();
                let host_state = b["hostState"].as_str().unwrap_or("").to_owned();
                let bound = code
                    .strip_prefix("h-")
                    .and_then(|n| n.parse::<usize>().ok())
                    .and_then(|n| hs.lock().unwrap().get(n).cloned());
                if bound.as_deref() != Some(host_state.as_str()) {
                    return (StatusCode::FORBIDDEN, Json(json!({"error":"state_mismatch","message":"hostState does not match OAuth transaction"})));
                }
                rd.lock().unwrap().push((code.clone(), host_state));
                return match b["platform"].as_str() {
                    Some("discord") => (StatusCode::OK, Json(json!({"handoff":{"platform":"discord","connectionId":"","guildId":"G_42","guildName":"Acme Guild","botUserId":"D_BOT"}}))),
                    _ => (StatusCode::OK, Json(json!({"handoff":{"platform":"slack","connectionId":"","teamId":"T1ACME01","teamName":"Acme","botUserId":"U1BOT001","botToken":"xoxb-CANARY","expiresIn":3600,"scope":"chat:write"}}))),
                };
            }
            if path == "/v1/channels/oauth/ack" {
                return (StatusCode::OK, Json(json!({"ok":true,"acked":true})));
            }
            (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"})))
        }
    }));
    BindingBridge {
        url: spawn_router(app).await,
        host_states,
        redeemed,
    }
}

fn by_ref<'a>(
    state_ref: &'a str,
    handoff: &'a str,
    platform: Option<&'a str>,
) -> LoopbackOAuthCallback<'a> {
    LoopbackOAuthCallback {
        state_ref: Some(state_ref),
        handoff: Some(handoff),
        platform,
        ..Default::default()
    }
}

fn slack_connection_count(mgr: &UnifiedBotChannelsManager) -> usize {
    match mgr.list_connections(Some(ChannelPlatform::Slack)).unwrap() {
        BotChannelResult::Connections { connections } => connections.len(),
        _ => panic!("expected connections"),
    }
}

#[tokio::test]
async fn loopback_callback_finds_the_transaction_by_bridge_state_ref_and_redeems_with_the_host_state()
 {
    let dir = tempfile::tempdir().unwrap();
    let bridge = spawn_binding_bridge(Arc::new(|| {})).await;
    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge.url);
    let ctx = test_ctx();
    let s0 = start_oauth(&mgr, ChannelPlatform::Slack, None, None, None, &ctx).await;
    let s1 = start_oauth(&mgr, ChannelPlatform::Slack, None, None, None, &ctx).await;
    assert_eq!(
        *bridge.host_states.lock().unwrap(),
        vec![s0.clone(), s1.clone()]
    );

    // A valid reference with another transaction's handoff: the bridge refuses it, nothing is created and the
    // pending entry stays usable.
    let foreign = mgr
        .complete_loopback_callback(by_ref("jti-1", "h-0", Some("slack")), ctx.clone())
        .await;
    assert!(
        matches!(foreign, Err(UnifiedChannelError::Upstream(_))),
        "{foreign:?}"
    );
    assert_eq!(slack_connection_count(&mgr), 0);

    // The bridge's own redirect shape (handoff + platform + state_ref) completes, redeemed with the raw host state.
    let label = mgr
        .complete_loopback_callback(by_ref("jti-0", "h-0", Some("slack")), ctx.clone())
        .await
        .unwrap();
    assert_eq!(label, "Slack (Acme)");
    assert_eq!(
        bridge.redeemed.lock().unwrap().last().cloned(),
        Some(("h-0".to_owned(), s0.clone()))
    );
    assert_eq!(slack_connection_count(&mgr), 1);

    // Replay, an unknown reference, a reference on the wrong platform, nothing at all, and a state/state_ref
    // pair naming different transactions all fail without touching the bridge.
    let redeems = bridge.redeemed.lock().unwrap().len();
    for (cb, want_invalid_state) in [
        (by_ref("jti-0", "h-0", Some("slack")), true),
        (by_ref("jti-404", "h-1", Some("slack")), true),
        (by_ref("jti-1", "h-1", Some("discord")), true),
        (
            LoopbackOAuthCallback {
                state: Some(&s1),
                state_ref: Some("jti-0"),
                handoff: Some("h-1"),
                ..Default::default()
            },
            true,
        ),
        (
            LoopbackOAuthCallback {
                handoff: Some("h-1"),
                platform: Some("slack"),
                ..Default::default()
            },
            false,
        ),
    ] {
        let err = mgr
            .complete_loopback_callback(cb, ctx.clone())
            .await
            .unwrap_err();
        if want_invalid_state {
            assert!(matches!(err, UnifiedChannelError::InvalidState), "{err:?}");
        } else {
            assert!(
                matches!(err, UnifiedChannelError::InvalidRequest(_)),
                "{err:?}"
            );
        }
    }
    assert_eq!(bridge.redeemed.lock().unwrap().len(), redeems);

    // A consistent state + state_ref pair still completes; Discord resolves without a platform hint.
    let pair = LoopbackOAuthCallback {
        state: Some(&s1),
        state_ref: Some("jti-1"),
        handoff: Some("h-1"),
        platform: Some("slack"),
        error: None,
    };
    assert_eq!(
        mgr.complete_loopback_callback(pair, ctx.clone())
            .await
            .unwrap(),
        "Slack (Acme)"
    );
    let d2 = start_oauth(&mgr, ChannelPlatform::Discord, None, None, None, &ctx).await;
    assert_eq!(
        mgr.complete_loopback_callback(by_ref("jti-2", "h-2", None), ctx.clone())
            .await
            .unwrap(),
        "Discord (Acme Guild)"
    );
    assert_eq!(
        bridge.redeemed.lock().unwrap().last().cloned(),
        Some(("h-2".to_owned(), d2))
    );
}

#[tokio::test]
async fn loopback_provider_error_is_believed_only_for_a_known_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = spawn_binding_bridge(Arc::new(|| {})).await;
    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge.url);
    let ctx = test_ctx();
    let _s0 = start_oauth(&mgr, ChannelPlatform::Slack, None, None, None, &ctx).await;

    let forged = LoopbackOAuthCallback {
        state: Some("forged-state"),
        error: Some("access_denied"),
        platform: Some("slack"),
        ..Default::default()
    };
    assert!(matches!(
        mgr.complete_loopback_callback(forged, ctx.clone()).await,
        Err(UnifiedChannelError::InvalidState)
    ));
    let bare = LoopbackOAuthCallback {
        error: Some("access_denied"),
        ..Default::default()
    };
    assert!(matches!(
        mgr.complete_loopback_callback(bare, ctx.clone()).await,
        Err(UnifiedChannelError::InvalidRequest(_))
    ));

    let known = LoopbackOAuthCallback {
        state_ref: Some("jti-0"),
        error: Some("access_denied"),
        platform: Some("slack"),
        ..Default::default()
    };
    assert!(matches!(
        mgr.complete_loopback_callback(known, ctx.clone()).await,
        Err(UnifiedChannelError::OAuthDenied)
    ));
    assert!(
        bridge.redeemed.lock().unwrap().is_empty(),
        "no redeem on a provider error"
    );
    assert_eq!(
        mgr.pending_oauth.len(),
        1,
        "a provider error changes no pending state"
    );
}

#[tokio::test]
async fn start_oauth_fails_before_returning_a_url_when_the_bridge_reference_cannot_be_stored() {
    let dir = tempfile::tempdir().unwrap();
    let pending_dir = dir.path().join("pending");
    let pending =
        Arc::new(PendingChannelOAuthStore::open(pending_dir.join("pending_oauth.json")).unwrap());
    let break_dir = pending_dir.clone();
    // The bridge answers after the host persisted the entry; then the store's folder becomes a plain file.
    let bridge = spawn_binding_bridge(Arc::new(move || {
        let _ = std::fs::remove_dir_all(&break_dir);
        std::fs::write(&break_dir, b"not a directory").unwrap();
    }))
    .await;
    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr_with_pending(dir.path(), d_api, None, &bridge.url, pending);
    let res = mgr
        .handle_op(
            BotChannelOp::StartOAuth {
                platform: ChannelPlatform::Slack,
                connection_id: None,
                target_bot_id: None,
                callback_origin: None,
                client_surface: None,
            },
            test_ctx(),
        )
        .await;
    assert!(
        matches!(res, Err(UnifiedChannelError::Internal(_))),
        "{res:?}"
    );
}

#[tokio::test]
async fn start_oauth_refuses_a_browser_callback_the_bridge_gave_no_reference_for() {
    // An init answer without stateJti: a loopback or deep-link callback could never name the transaction.
    let app = Router::new().fallback(post(|uri: Uri| async move {
        if uri.path().ends_with("/oauth/init") {
            (StatusCode::OK, Json(json!({"authorizeUrl":"https://provider.example/authorize","expiresAt":1_900_000_000u64})))
        } else {
            (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"})))
        }
    }));
    let bridge_url = spawn_router(app).await;
    let dir = tempfile::tempdir().unwrap();
    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge_url);
    let start = |platform, callback_origin: Option<&str>| BotChannelOp::StartOAuth {
        platform,
        connection_id: None,
        target_bot_id: None,
        callback_origin: callback_origin.map(str::to_owned),
        client_surface: None,
    };
    for (platform, origin) in [
        (ChannelPlatform::Slack, None),
        (ChannelPlatform::Discord, Some("goat2://oauth/callback")),
    ] {
        let res = mgr.handle_op(start(platform, origin), test_ctx()).await;
        assert!(
            matches!(res, Err(UnifiedChannelError::Upstream(ref m)) if m.contains("stateJti")),
            "{res:?}"
        );
        assert_eq!(
            mgr.pending_oauth.len(),
            0,
            "the refused start leaves no pending entry"
        );
    }
    // The manual page needs no reference: the pending banner holds the host state.
    let res = mgr
        .handle_op(start(ChannelPlatform::Slack, Some("manual")), test_ctx())
        .await;
    assert!(
        matches!(res, Ok(BotChannelResult::OAuthStart { .. })),
        "{res:?}"
    );
    assert_eq!(mgr.pending_oauth.len(), 1);
}

#[tokio::test]
async fn telegram_managed_new_unlinked_link_rejected_callback_and_400_fallback_e2e() {
    let dir = tempfile::tempdir().unwrap();
    let (sent_tx, mut sent_rx) = mpsc::unbounded_channel::<Value>();
    let html_400_once = Arc::new(AtomicBool::new(false));
    let bridge_url = spawn_router(
        Router::new()
            .route(
                "/v1/host/connect",
                get(move |ws: WebSocketUpgrade| async move {
                    ws.on_upgrade(move |mut s| async move {
                        let frames = [
                            json!({"type":"connected","expiresAt":1_900_000_000u64}),
                            // botId: "main" (GOAT target bot) must NOT overwrite telegram_connections.bot_id
                            json!({"type":"telegram_deeplink_bound","deliveryId":"del-b1","connectionId":"tg-managed-e2e","chatId":"555001","nonce":"tg-nonce-e2e","chatTitle":"Jun","botId":"main","botUsername":"trygoat_ai_bot","telegramUserId":"555001"}),
                            // 1. Unlinked user in DM -> AccountNotLinked notice (once; 2nd within 60s throttled)
                            json!({"type":"inbound_event","deliveryId":"del-u1","event":{"platform":"telegram","kind":"message","externalScopeId":"555001","connectionId":"tg-managed-e2e","channelId":"555001","messageId":"1","senderId":"888888","senderName":"stranger","text":"hi","dedupKey":"telegram:update:7101"}}),
                            json!({"type":"inbound_event","deliveryId":"del-u1b","event":{"platform":"telegram","kind":"message","externalScopeId":"555001","connectionId":"tg-managed-e2e","channelId":"555001","messageId":"101","senderId":"888888","senderName":"stranger","text":"spam","dedupKey":"telegram:update:71011"}}),
                            // 1b. Unlinked user in group -> silent (NEVER spam groups!)
                            json!({"type":"inbound_event","deliveryId":"del-ug1","event":{"platform":"telegram","kind":"message","externalScopeId":"-100777","connectionId":"tg-managed-e2e","channelId":"-100777","messageId":"102","senderId":"777777","senderName":"groupstranger","text":"hello group","dedupKey":"telegram:update:71012"}}),
                            // 1c. Unlinked user sending managed_bot_created -> REJECTED (never calls getManagedBotToken!)
                            json!({"type":"inbound_event","deliveryId":"del-mb-unauth","event":{"platform":"telegram","kind":"managed_bot_created","externalScopeId":"555001","connectionId":"tg-managed-e2e","channelId":"555001","senderId":"888888","managedBotId":"999999","dedupKey":"telegram:update:71013"}}),
                            // 1d. Linked FullAccess owner sending managed_bot_created -> calls getManagedBotToken with x-goat-node-id == "node-e2e"
                            json!({"type":"inbound_event","deliveryId":"del-mb-auth","event":{"platform":"telegram","kind":"managed_bot_created","externalScopeId":"555001","connectionId":"tg-managed-e2e","channelId":"555001","senderId":"555001","managedBotId":"888001","dedupKey":"telegram:update:71014"}}),
                            // 2. Unlinked user sends bad link code -> LinkCodeRejected notice
                            json!({"type":"inbound_event","deliveryId":"del-u2","event":{"platform":"telegram","kind":"message","externalScopeId":"555001","connectionId":"tg-managed-e2e","channelId":"555001","messageId":"2","senderId":"888888","senderName":"stranger","text":"link BADCODE123","dedupKey":"telegram:update:7102"}}),
                            // 3. Linked owner sends first message -> creates thread T1
                            json!({"type":"inbound_event","deliveryId":"del-m1","event":{"platform":"telegram","kind":"message","externalScopeId":"555001","connectionId":"tg-managed-e2e","channelId":"555001","messageId":"3","senderId":"555001","senderName":"jun","text":"first msg","dedupKey":"telegram:update:7103"}}),
                            // 4. Linked owner sends /new -> resets conversation & replies confirmation
                            json!({"type":"inbound_event","deliveryId":"del-m2","event":{"platform":"telegram","kind":"message","externalScopeId":"555001","connectionId":"tg-managed-e2e","channelId":"555001","messageId":"4","senderId":"555001","senderName":"jun","text":"/new","dedupKey":"telegram:update:7104"}}),
                            // 5. Linked owner sends next message -> creates brand-new thread T2 != T1
                            json!({"type":"inbound_event","deliveryId":"del-m3","event":{"platform":"telegram","kind":"message","externalScopeId":"555001","connectionId":"tg-managed-e2e","channelId":"555001","messageId":"5","senderId":"555001","senderName":"jun","text":"second fresh msg","dedupKey":"telegram:update:7105"}}),
                            // 6. Callback query -> answers callback query via bridge
                            json!({"type":"inbound_event","deliveryId":"del-cb1","event":{"platform":"telegram","kind":"interaction","externalScopeId":"555001","connectionId":"tg-managed-e2e","channelId":"555001","callbackQueryId":"cbq-42","senderId":"555001","senderName":"jun","text":"approve:1","dedupKey":"telegram:update:7106"}}),
                        ];
                        for f in frames {
                            let _ = s.send(AxumMsg::Text(f.to_string().into())).await;
                        }
                        while let Some(Ok(_)) = s.next().await {}
                    })
                }),
            )
            .fallback(post(move |uri: Uri, headers: axum::http::HeaderMap, Json(b): Json<Value>| {
                let (stx, html_400_once) = (sent_tx.clone(), html_400_once.clone());
                async move {
                    match uri.path() {
                        "/v1/channels/telegram/deeplink/start" => (
                            StatusCode::OK,
                            Json(json!({"deepLinkUrl":"https://t.me/trygoat_ai_bot?start=tg-nonce-e2e","nonce":"tg-nonce-e2e","expiresAt":1_900_000_000u64})),
                        ),
                        "/v1/channels/telegram/send" => {
                            let node_hdr = headers
                                .get("x-goat-node-id")
                                .and_then(|v| v.to_str().ok())
                                .unwrap_or("");
                            if node_hdr != "node-e2e" {
                                return (
                                    StatusCode::FORBIDDEN,
                                    Json(json!({"error":"node_id_mismatch","detail":format!("got {node_hdr}")})),
                                );
                            }
                            let _ = stx.send(b.clone());
                            if b["method"] == "getManagedBotToken" {
                                return (StatusCode::BAD_REQUEST, Json(json!({"error":"telegram_upstream_error","detail":"mock stop after node-id check"})));
                            }
                            if b["method"] == "sendMessage"
                                && b["payload"]["parse_mode"] == "HTML"
                                && b["payload"]["text"]
                                    .as_str()
                                    .is_some_and(|t| t.contains("TRIGGER_HTML_400"))
                                && !html_400_once.swap(true, Ordering::SeqCst)
                            {
                                return (
                                    StatusCode::BAD_REQUEST,
                                    Json(json!({"error":"telegram_upstream_error","detail":"Bad Request: can't parse entities: unsupported tag"})),
                                );
                            }
                            (StatusCode::OK, Json(json!({"ok":true,"messageId":"9001"})))
                        }
                        _ => (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"}))),
                    }
                }
            })),
    )
    .await;

    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge_url)
        .with_outbox_flush_interval(Duration::from_millis(20));
    let ctx = test_ctx();
    let (sink, mut inbound_rx) = MockSink::new(Some(("jwt-e2e".into(), "node-e2e".into())));
    mgr.start(sink.clone());

    let _ = start_oauth(
        &mgr,
        ChannelPlatform::Telegram,
        Some("tg-managed-e2e"),
        None,
        None,
        &ctx,
    )
    .await;

    let mut received = Vec::new();
    for _ in 0..3 {
        received.push(
            tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    assert_eq!(channel_body(&received[0]), "first msg");
    assert_eq!(channel_body(&received[1]), "second fresh msg");
    assert_ne!(
        received[0].suggested_thread_id, received[1].suggested_thread_id,
        "/new must create a new GOAT thread"
    );
    assert_eq!(channel_body(&received[2]), "approve:1");

    // Non-numeric GOAT botId "main" must NOT be stored as telegram_connections.bot_id
    let persisted = mgr
        .telegram()
        .store()
        .get_connection("tg-managed-e2e")
        .unwrap()
        .unwrap();
    assert_eq!(persisted.bot_id, None);

    // Emit an assistant reply that triggers HTTP 400 "can't parse entities" -> falls back to plain text
    sink.emit_bot_reply(
        &ThreadId::new(received[1].suggested_thread_id.clone()),
        9,
        "TRIGGER_HTML_400 **bold** [build](goat-thread://v1/x)",
    );

    let mut unlinked_dm_count = 0usize;
    let mut saw_group_unlinked = false;
    let mut saw_unauth_managed_bot = false;
    let mut saw_auth_managed_bot_token_call = false;
    let mut saw_link_rejected = false;
    let mut saw_new_reset = false;
    let mut saw_answer_cb = false;
    let mut saw_plain_fallback = false;
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    while tokio::time::Instant::now() < deadline
        && !(unlinked_dm_count >= 1
            && saw_auth_managed_bot_token_call
            && saw_link_rejected
            && saw_new_reset
            && saw_answer_cb
            && saw_plain_fallback)
    {
        if let Ok(Some(req)) =
            tokio::time::timeout(Duration::from_millis(250), sent_rx.recv()).await
        {
            let method = req["method"].as_str().unwrap_or("");
            let text = req["payload"]["text"].as_str().unwrap_or("");
            if method == "getManagedBotToken" {
                if req["payload"]["user_id"] == 999999 {
                    saw_unauth_managed_bot = true;
                }
                if req["payload"]["user_id"] == 888001 {
                    saw_auth_managed_bot_token_call = true;
                }
            }
            if method == "answerCallbackQuery" && req["payload"]["callback_query_id"] == "cbq-42" {
                saw_answer_cb = true;
            }
            if text.contains("Link your Telegram account to GOAT first") {
                if req["chatId"] == "-100777" {
                    saw_group_unlinked = true;
                } else {
                    unlinked_dm_count += 1;
                }
            }
            if text.contains("Invalid or expired link code") {
                saw_link_rejected = true;
            }
            if text.contains("Started a new GOAT conversation") {
                saw_new_reset = true;
            }
            if text == "TRIGGER_HTML_400 **bold** build"
                && req["payload"].get("parse_mode").is_none()
            {
                saw_plain_fallback = true;
            }
        }
    }
    assert_eq!(
        unlinked_dm_count, 1,
        "expected exactly 1 AccountNotLinked DM notice (2nd throttled)"
    );
    assert!(
        !saw_group_unlinked,
        "group chats must NEVER receive AccountNotLinked notice spam"
    );
    assert!(
        !saw_unauth_managed_bot,
        "unlinked user must NEVER trigger getManagedBotToken"
    );
    assert!(
        saw_auth_managed_bot_token_call,
        "linked FullAccess owner must trigger getManagedBotToken with valid x-goat-node-id"
    );
    assert!(saw_link_rejected, "expected LinkCodeRejected notice");
    assert!(saw_new_reset, "expected /new reset confirmation notice");
    assert!(saw_answer_cb, "expected answerCallbackQuery call");
    assert!(
        saw_plain_fallback,
        "expected plain-text fallback retry on Managed 400 entity parse error"
    );
    mgr.shutdown().await;
}

#[tokio::test]
async fn telegram_byob_chunking_audio_voice_409_error_and_managed_bot_autostart_e2e() {
    let dir = tempfile::tempdir().unwrap();
    let poll_step = Arc::new(AtomicUsize::new(0));
    let child_polled = Arc::new(AtomicBool::new(false));
    let (sent_tx, mut sent_rx) = mpsc::unbounded_channel::<Value>();
    let tg_url = spawn_router(Router::new().fallback(any({
        let (poll_step, child_polled, sent_tx) =
            (poll_step.clone(), child_polled.clone(), sent_tx.clone());
        move |uri: Uri, body: String| {
            let (poll_step, child_polled, sent_tx) =
                (poll_step.clone(), child_polled.clone(), sent_tx.clone());
            async move {
                let p = uri.path();
                if p.contains("MANAGED_CHILD_TOKEN") {
                    if p.ends_with("/getMe") {
                        return (
                            StatusCode::OK,
                            Json(json!({"ok":true,"result":{"id":99001,"is_bot":true,"first_name":"Child","username":"my_child_bot"}})),
                        );
                    }
                    if p.ends_with("/getUpdates") {
                        child_polled.store(true, Ordering::SeqCst);
                        return (StatusCode::OK, Json(json!({"ok":true,"result":[]})));
                    }
                    return (StatusCode::OK, Json(json!({"ok":true,"result":true})));
                }
                if p.ends_with("/getMe") {
                    (
                        StatusCode::OK,
                        Json(json!({"ok":true,"result":{"id":777,"is_bot":true,"first_name":"Mgr","username":"MgrBot"}})),
                    )
                } else if p.ends_with("/getFile") {
                    (
                        StatusCode::OK,
                        Json(json!({"ok":true,"result":{"file_id":"voice-1","file_path":"voice/clip.ogg","file_size":42}})),
                    )
                } else if p.ends_with("/getManagedBotToken") {
                    (
                        StatusCode::OK,
                        Json(json!({"ok":true,"result":"99001:MANAGED_CHILD_TOKEN"})),
                    )
                } else if p.ends_with("/getUpdates") {
                    let step = poll_step.fetch_add(1, Ordering::SeqCst);
                    if step == 0 {
                        (
                            StatusCode::OK,
                            Json(json!({"ok":true,"result":[
                                {"update_id":801,"message":{"message_id":11,"chat":{"id":6060,"type":"private"},"from":{"id":6060,"is_bot":false,"first_name":"Jun"},"date":1700000000,"caption":"hear this","voice":{"file_id":"voice-1","mime_type":"audio/ogg","file_size":42}}},
                                {"update_id":802,"managed_bot":{"user":{"id":6060,"is_bot":false,"first_name":"Jun"},"bot":{"id":99001,"is_bot":true,"first_name":"Child","username":"my_child_bot"}}}
                            ]})),
                        )
                    } else if step == 2 {
                        (
                            StatusCode::CONFLICT,
                            Json(json!({"ok":false,"error_code":409,"description":"Conflict: terminated by other getUpdates request"})),
                        )
                    } else {
                        (StatusCode::OK, Json(json!({"ok":true,"result":[]})))
                    }
                } else if p.ends_with("/sendMessage") {
                    let _ = sent_tx.send(serde_json::from_str(&body).unwrap_or(Value::Null));
                    (
                        StatusCode::OK,
                        Json(json!({"ok":true,"result":{"message_id":555}})),
                    )
                } else {
                    (StatusCode::OK, Json(json!({"ok":true,"result":true})))
                }
            }
        }
    })))
    .await;

    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, Some(tg_url), "http://127.0.0.1:1")
        .with_outbox_flush_interval(Duration::from_millis(20))
        .with_telegram_poll_timeout_secs(Some(1));
    mgr.handle_op(
        BotChannelOp::ConfigureByob {
            platform: ChannelPlatform::Telegram,
            connection_id: Some("tg-mgr-byob".into()),
            enabled: true,
            auth_mode: Some(ChannelAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::FullAccess),
            channel_scope: Some(ChannelScope::All),
            allowed_scope_ids: None,
            bot_bindings: None,
            credentials: Some(ChannelCredentialsInput {
                bot_token: Some(SecretPlaintext::new("777:MGR_SECRET_TOKEN")),
                ..Default::default()
            }),
        },
        test_ctx(),
    )
    .await
    .unwrap();
    // Link verified FullAccess owner "6060" on the parent BYOB manager bot so managed_bot
    // provisioning is authorized (unlinked users must NOT be able to provision FullAccess bots).
    mgr.telegram()
        .store()
        .link_user(
            "tg-mgr-byob",
            "6060",
            "owner",
            RuntimeMode::FullAccess,
            None,
            1_000,
        )
        .unwrap();

    let (sink, mut inbound_rx) = MockSink::new(None);
    mgr.start(sink.clone());

    // 1. Voice attachment extracted in BYOB polling
    let msg = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(msg.attachments.len(), 1);
    assert_eq!(msg.attachments[0].filename.as_deref(), Some("voice.ogg"));

    // 2. Managed bot auto-provisioned, owner auto-linked, and BYOB polling worker started immediately!
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    while tokio::time::Instant::now() < deadline && !child_polled.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll interval waiting for async child poller
    }
    assert!(
        child_polled.load(Ordering::SeqCst),
        "newly provisioned managed bot must start polling immediately without host restart"
    );
    let (_, child_links) = mgr
        .telegram()
        .get_connection("telegram-managed-bot-99001")
        .unwrap()
        .expect("managed bot connection exists");
    assert_eq!(child_links.len(), 1);
    assert_eq!(child_links[0].external_user_id, "6060");

    // 3. Long BYOB reply (> 4,096 chars when HTML-escaped) is chunked cleanly into >= 2 sendMessage calls
    let long_reply = format!("```xml\n{}\n```", "<".repeat(2_000));
    sink.emit_bot_reply(&ThreadId::new(msg.suggested_thread_id), 21, &long_reply);
    let mut chunk_count = 0usize;
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    while tokio::time::Instant::now() < deadline && chunk_count < 2 {
        if let Ok(Some(sent)) =
            tokio::time::timeout(Duration::from_millis(200), sent_rx.recv()).await
        {
            let text = sent["text"].as_str().unwrap_or("");
            assert!(
                text.chars().count() <= 4_096,
                "every BYOB Telegram chunk must fit <= 4096 chars"
            );
            if text.contains("&lt;") {
                chunk_count += 1;
            }
        }
    }
    assert!(
        chunk_count >= 2,
        "long BYOB reply must be split into multiple chunks"
    );

    // 4. 409 Conflict marks connection status as Error with redacted last_error
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    let mut saw_error = false;
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some((cfg, _))) = mgr.telegram().get_connection("tg-mgr-byob")
            && cfg.status == ChannelConnectionStatus::Error
        {
            let err = cfg.last_error.as_deref().unwrap_or("");
            assert!(err.contains("409"));
            assert!(!err.contains("MGR_SECRET_TOKEN"));
            saw_error = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll interval waiting for async 409 error status
    }
    assert!(
        saw_error,
        "409 Conflict must transition BYOB connection to Error"
    );
    mgr.shutdown().await;
}

#[tokio::test]
async fn bridge_ws_respawns_after_dead_worker_on_sync_bridge_runner() {
    let dir = tempfile::tempdir().unwrap();
    let connects = Arc::new(AtomicUsize::new(0));
    let bridge_url = spawn_router(Router::new().route(
        "/v1/host/connect",
        get({
            let connects = connects.clone();
            move |ws: WebSocketUpgrade| {
                let n = connects.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        return axum::response::IntoResponse::into_response((
                            StatusCode::UNAUTHORIZED,
                            "expired jwt",
                        ));
                    }
                    axum::response::IntoResponse::into_response(ws.on_upgrade(
                        move |mut s| async move {
                            let _ = s
                                .send(AxumMsg::Text(
                                    json!({"type":"connected","expiresAt":1_900_000_000u64})
                                        .to_string()
                                        .into(),
                                ))
                                .await;
                            while let Some(Ok(_)) = s.next().await {}
                        },
                    ))
                }
            }
        }),
    ))
    .await;

    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge_url);
    mgr.telegram()
        .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
            connection_id: Some("tg-respawn".into()),
            chat_id: "7070".into(),
            chat_title: Some("Respawn".into()),
            bot_id: None,
            bot_username: Some("trygoat_ai_bot".into()),
            target_bot_id: None,
            linked_external_user_id: Some("7070".into()),
            linked_goat_account_id: Some("owner".into()),
            now_ms: 1_000,
        })
        .unwrap();
    let (sink, _rx) = MockSink::new(Some(("jwt-1".into(), "node-1".into())));
    mgr.start(sink);

    // Wait for first WS attempt (401 -> worker finishes), then call sync_bridge_runner() until it
    // detects the finished bridge_worker handle and respawns a second connection.
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    while tokio::time::Instant::now() < deadline && connects.load(Ordering::SeqCst) < 1 {
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll interval waiting for initial WS handshake
    }
    assert_eq!(connects.load(Ordering::SeqCst), 1);

    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    while tokio::time::Instant::now() < deadline && connects.load(Ordering::SeqCst) < 2 {
        mgr.supervisor().sync_bridge_runner();
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll interval waiting for bridge_worker exit and respawn
    }
    assert!(
        connects.load(Ordering::SeqCst) >= 2,
        "sync_bridge_runner must respawn finished bridge_worker"
    );
    mgr.shutdown().await;
}

#[tokio::test]
async fn managed_slack_oauth_auto_links_installer_and_strips_app_mention() {
    let dir = tempfile::tempdir().unwrap();
    let ws_frames = vec![
        json!({"type":"connected","expiresAt":1_900_000_000u64}),
        json!({"type":"inbound_event","deliveryId":"m-1","event":{"platform":"slack","kind":"message","eventType":"app_mention","externalScopeId":"T1AUTO01","connectionId":"slack-T1AUTO01","channelId":"C1GEN001","messageId":"1700.10","senderId":"U1OWNER01","text":"<@U1BOT001> summarize status","dedupKey":"slack:event:EvAuto1"}}),
    ];
    let bridge_url = spawn_router(
        Router::new()
            .route(
                "/v1/host/connect",
                get(move |ws: WebSocketUpgrade| {
                    let frames = ws_frames.clone();
                    async move {
                        ws.on_upgrade(move |mut s| async move {
                            for f in frames {
                                let _ = s.send(AxumMsg::Text(f.to_string().into())).await;
                            }
                            while let Some(Ok(_)) = s.next().await {}
                        })
                    }
                }),
            )
            .fallback(post(|uri: Uri, Json(b): Json<Value>| async move {
                match uri.path() {
                    "/v1/channels/slack/oauth/init" => (
                        StatusCode::OK,
                        Json(json!({"authorizeUrl":"https://slack.com/oauth/v2/authorize","stateJti":"jti-auto","expiresAt":1_900_000_000u64})),
                    ),
                    "/v1/channels/oauth/redeem" if b["handoffCode"] == "code-owner" => (
                        StatusCode::OK,
                        Json(json!({"handoff":{"platform":"slack","connectionId":"slack-T1AUTO01","teamId":"T1AUTO01","teamName":"Auto","botUserId":"U1BOT001","authedUserId":"U1OWNER01","botToken":"xoxb-AUTO-1","expiresIn":3600,"scope":"chat:write,commands"}})),
                    ),
                    "/v1/channels/oauth/redeem" if b["handoffCode"] == "code-bot-self" => (
                        StatusCode::OK,
                        Json(json!({"handoff":{"platform":"slack","connectionId":"slack-T2SELF02","teamId":"T2SELF02","teamName":"Self","botUserId":"U2BOT002","authedUserId":"U2BOT002","botToken":"xoxb-AUTO-2","expiresIn":3600,"scope":"chat:write"}})),
                    ),
                    "/v1/channels/oauth/redeem" if b["handoffCode"] == "code-generic-uid" => (
                        StatusCode::OK,
                        Json(json!({"handoff":{"platform":"slack","connectionId":"slack-T3GEN03","teamId":"T3GEN03","teamName":"Gen","botUserId":"U3BOT003","userId":"U3WRONG03","botToken":"xoxb-AUTO-3","expiresIn":3600,"scope":"chat:write"}})),
                    ),
                    "/v1/channels/oauth/ack" => (StatusCode::OK, Json(json!({"ok":true,"acked":true}))),
                    _ => (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"}))),
                }
            })),
    )
    .await;

    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge_url)
        .with_outbox_flush_interval(Duration::from_millis(20));
    let ctx = test_ctx();

    // 1. Valid authedUserId auto-links installer to "owner" with FullAccess.
    let s1 = start_oauth(
        &mgr,
        ChannelPlatform::Slack,
        Some("slack-T1AUTO01"),
        None,
        None,
        &ctx,
    )
    .await;
    let BotChannelResult::Connection { linked_users, .. } = mgr
        .handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Slack,
                state: s1,
                handoff_code: SecretPlaintext::new("code-owner"),
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!("expected Connection result");
    };
    assert_eq!(linked_users.len(), 1);
    assert_eq!(linked_users[0].external_user_id, "U1OWNER01");
    assert_eq!(linked_users[0].goat_account_id, "owner");
    let stored_links = mgr.slack().list_linked_users("slack-T1AUTO01").unwrap();
    assert_eq!(stored_links.len(), 1);
    assert_eq!(
        stored_links[0].runtime_mode_ceiling,
        RuntimeMode::FullAccess
    );

    // 2. authedUserId matching botUserId must NOT auto-link the bot itself.
    let s2 = start_oauth(
        &mgr,
        ChannelPlatform::Slack,
        Some("slack-T2SELF02"),
        None,
        None,
        &ctx,
    )
    .await;
    let BotChannelResult::Connection {
        linked_users: l2, ..
    } = mgr
        .handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Slack,
                state: s2,
                handoff_code: SecretPlaintext::new("code-bot-self"),
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!("expected Connection result");
    };
    assert!(l2.is_empty(), "botUserId must never be auto-linked");

    // 3. Generic userId field must NOT be trusted for Slack OAuth auto-link.
    let s3 = start_oauth(
        &mgr,
        ChannelPlatform::Slack,
        Some("slack-T3GEN03"),
        None,
        None,
        &ctx,
    )
    .await;
    let BotChannelResult::Connection {
        linked_users: l3, ..
    } = mgr
        .handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Slack,
                state: s3,
                handoff_code: SecretPlaintext::new("code-generic-uid"),
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!("expected Connection result");
    };
    assert!(
        l3.is_empty(),
        "generic userId must not auto-link Slack owner"
    );

    // 4. Immediately after OAuth (default Linked mode), installer @mention is admitted with <@U1BOT001> stripped.
    let (sink, mut inbound_rx) = MockSink::new(Some(("jwt-live".into(), "node-live".into())));
    mgr.start(sink);
    let msg = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(msg.platform, ChannelPlatform::Slack);
    assert!(msg.linked);
    assert_eq!(msg.effective_runtime_mode, RuntimeMode::FullAccess);
    assert_eq!(msg.text, "summarize status");
    mgr.shutdown().await;
}

#[tokio::test]
async fn managed_slack_replies_on_unlinked_and_link_codes_and_handles_slash_new() {
    let dir = tempfile::tempdir().unwrap();
    let (frame_tx, frame_rx) = mpsc::unbounded_channel::<Value>();
    let frame_rx = Arc::new(tokio::sync::Mutex::new(Some(frame_rx)));
    let (post_tx, mut post_rx) = mpsc::unbounded_channel::<Value>();

    let bridge_url = spawn_router(
        Router::new()
            .route(
                "/v1/host/connect",
                get(move |ws: WebSocketUpgrade| {
                    let frame_rx = frame_rx.clone();
                    async move {
                        ws.on_upgrade(move |mut s| async move {
                            let _ = s
                                .send(AxumMsg::Text(
                                    json!({"type":"connected","expiresAt":1_900_000_000u64})
                                        .to_string()
                                        .into(),
                                ))
                                .await;
                            let mut rx = frame_rx.lock().await.take().unwrap();
                            while let Some(f) = rx.recv().await {
                                if s.send(AxumMsg::Text(f.to_string().into())).await.is_err() {
                                    break;
                                }
                            }
                            while let Some(Ok(_)) = s.next().await {}
                        })
                    }
                }),
            )
            .fallback(post(|uri: Uri, Json(_b): Json<Value>| async move {
                match uri.path() {
                    "/v1/channels/slack/oauth/init" => (
                        StatusCode::OK,
                        Json(json!({"authorizeUrl":"https://slack.com/oauth/v2/authorize","stateJti":"jti-reply","expiresAt":1_900_000_000u64})),
                    ),
                    "/v1/channels/oauth/redeem" => (
                        StatusCode::OK,
                        Json(json!({"handoff":{"platform":"slack","connectionId":"slack-T1RPLY01","teamId":"T1RPLY01","teamName":"Reply","botUserId":"U1BOT001","botToken":"xoxb-RPLY-1","expiresIn":3600,"scope":"chat:write,commands"}})),
                    ),
                    "/v1/channels/oauth/ack" => (StatusCode::OK, Json(json!({"ok":true,"acked":true}))),
                    _ => (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"}))),
                }
            })),
    )
    .await;

    let slack_url = spawn_router(Router::new().route(
        "/chat.postMessage",
        post(move |Json(b): Json<Value>| {
            let post_tx = post_tx.clone();
            async move {
                let _ = post_tx.send(b);
                (StatusCode::OK, Json(json!({"ok":true,"ts":"1700.999"})))
            }
        }),
    ))
    .await;

    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge_url)
        .with_slack_api_base(slack_url)
        .with_outbox_flush_interval(Duration::from_millis(20));
    let ctx = test_ctx();

    let s0 = start_oauth(
        &mgr,
        ChannelPlatform::Slack,
        Some("slack-T1RPLY01"),
        None,
        None,
        &ctx,
    )
    .await;
    mgr.handle_op(
        BotChannelOp::CompleteOAuth {
            platform: ChannelPlatform::Slack,
            state: s0,
            handoff_code: SecretPlaintext::new("code-no-installer"),
        },
        ctx.clone(),
    )
    .await
    .unwrap();

    let (sink, mut inbound_rx) = MockSink::new(Some(("jwt-live".into(), "node-live".into())));
    mgr.start(sink.clone());

    // 1. Unlinked user mentions @GOAT in #general -> receives guidance reply in thread; ZERO inbound delivery.
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-1","event":{"platform":"slack","kind":"message","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"C1GEN001","messageId":"1700.100","senderId":"U2ALICE01","text":"<@U1BOT001> hello","dedupKey":"slack:event:EvU1"}}))
        .unwrap();
    let p1 = tokio::time::timeout(TEST_TIMEOUT, post_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(p1["channel"].as_str(), Some("C1GEN001"));
    assert_eq!(p1["thread_ts"].as_str(), Some("1700.100"));
    assert!(
        p1["blocks"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("Settings > Channels > Slack"),
        "expected unlinked guidance reply, got: {p1}"
    );
    assert!(inbound_rx.try_recv().is_err());

    // 2. Immediately within 60s, unlinked user DMs invalid link code -> receives invalid-code reply (separate cooldown).
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-2","event":{"platform":"slack","kind":"message","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"D1ALICE01","messageId":"1700.101","senderId":"U2ALICE01","text":"link BADCODE1","dedupKey":"slack:event:EvU2"}}))
        .unwrap();
    let p2 = tokio::time::timeout(TEST_TIMEOUT, post_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(p2["channel"].as_str(), Some("D1ALICE01"));
    assert!(
        p2["text"]
            .as_str()
            .unwrap_or("")
            .contains("invalid or expired"),
        "expected invalid link code reply, got: {p2}"
    );

    // 3. Issue a real link code, user DMs `link <CODE>` -> receives confirmation reply!
    let BotChannelResult::LinkCode { link_code } = mgr
        .handle_op(
            BotChannelOp::IssueLinkCode {
                platform: ChannelPlatform::Slack,
                connection_id: "slack-T1RPLY01".into(),
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    else {
        panic!("expected LinkCode");
    };
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-3","event":{"platform":"slack","kind":"message","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"D1ALICE01","messageId":"1700.102","senderId":"U2ALICE01","text":format!("link {}", link_code.code),"dedupKey":"slack:event:EvU3"}}))
        .unwrap();
    let p3 = tokio::time::timeout(TEST_TIMEOUT, post_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(p3["channel"].as_str(), Some("D1ALICE01"));
    assert!(
        p3["text"].as_str().unwrap_or("").contains("linked to GOAT"),
        "expected link confirmation reply, got: {p3}"
    );

    // 4. Linked user sends DM -> tid1; runs slash command `/new` -> confirmation with NO thread_ts; next DM -> fresh tid2 != tid1!
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-4","event":{"platform":"slack","kind":"message","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"D1ALICE01","messageId":"1700.103","senderId":"U2ALICE01","text":"first dm","dedupKey":"slack:event:EvU4"}}))
        .unwrap();
    let m1 = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(m1.text, "first dm");

    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-5","event":{"platform":"slack","kind":"slash_command","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"D1ALICE01","messageId":"trig-dm-new","interactionId":"trig-dm-new","senderId":"U2ALICE01","text":"/new","dedupKey":"slack:command:T1RPLY01:trig-dm-new"}}))
        .unwrap();
    let p4 = tokio::time::timeout(TEST_TIMEOUT, post_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(p4["channel"].as_str(), Some("D1ALICE01"));
    assert!(p4.get("thread_ts").is_none());

    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-6","event":{"platform":"slack","kind":"message","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"D1ALICE01","messageId":"1700.104","senderId":"U2ALICE01","text":"second dm","dedupKey":"slack:event:EvU5"}}))
        .unwrap();
    let m2 = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(m2.text, "second dm");
    assert_ne!(
        m2.suggested_thread_id, m1.suggested_thread_id,
        "/new in DM must route subsequent DMs to a fresh thread"
    );

    // 5. Slash command `/new fresh topic` in channel starts fresh thread with stripped prompt and posts reply without thread_ts!
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-7","event":{"platform":"slack","kind":"slash_command","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"C1GEN001","messageId":"trig-ch-new","interactionId":"trig-ch-new","senderId":"U2ALICE01","text":"/new fresh topic","dedupKey":"slack:command:T1RPLY01:trig-ch-new"}}))
        .unwrap();
    let m3 = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(m3.text, "fresh topic");
    let tool_target = crate::slack::tools::accepted_target(&m3.input_source).unwrap();
    assert_eq!(
        tool_target.thread_ts(),
        None,
        "a slash trigger is not a thread root"
    );
    assert_ne!(m3.suggested_thread_id, m2.suggested_thread_id);
    sink.emit_bot_reply(
        &ThreadId::new(m3.suggested_thread_id.clone()),
        1,
        "fresh answer",
    );
    let p5 = tokio::time::timeout(TEST_TIMEOUT, post_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(p5["channel"].as_str(), Some("C1GEN001"));
    assert_eq!(p5["text"].as_str(), Some("fresh answer"));
    assert!(
        p5.get("thread_ts").is_none(),
        "slash command reply must NOT send fake trigger_id as thread_ts: {p5}"
    );

    // 6. Ignored frames (interaction, bot echo, unmentioned channel chatter, duplicate message+app_mention pair) produce zero spam.
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-8","event":{"platform":"slack","kind":"interaction","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"C1GEN001","senderId":"U9OTHER01","dedupKey":"slack:interaction:T1RPLY01:i1"}}))
        .unwrap();
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-9","event":{"platform":"slack","kind":"message","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"C1GEN001","messageId":"1700.105","senderId":"U2ALICE01","botId":"B999BOT","text":"bot echo","dedupKey":"slack:event:EvBot1"}}))
        .unwrap();
    // Unsupported eventType (e.g. app_home_opened / reaction_added) must be ignored without spamming NEED_LINK!
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-9a","event":{"platform":"slack","kind":"message","eventType":"app_home_opened","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"D9HOME01","senderId":"U9HOME01","dedupKey":"slack:event:EvHome1"}}))
        .unwrap();
    // Unlinked coworker chatting in #general without mentioning the bot -> MUST NOT spam NEED_LINK or deliver!
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-9b","event":{"platform":"slack","kind":"message","eventType":"message","channelType":"channel","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"C1GEN001","messageId":"1700.1055","senderId":"U8COWORKER","text":"anyone want lunch?","dedupKey":"slack:event:EvChatter1"}}))
        .unwrap();
    // Duplicate Slack Events API pair: `message` with <@U1BOT001> + `app_mention` with <@U1BOT001> -> delivered ONCE!
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-9c","event":{"platform":"slack","kind":"message","eventType":"message","channelType":"channel","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"C1GEN001","messageId":"1700.106","senderId":"U2ALICE01","text":"<@U1BOT001> 안녕하세요","dedupKey":"slack:event:EvSentMsg1"}}))
        .unwrap();
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-10","event":{"platform":"slack","kind":"message","eventType":"app_mention","channelType":"channel","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"C1GEN001","messageId":"1700.106","senderId":"U2ALICE01","text":"<@U1BOT001> 안녕하세요","dedupKey":"slack:event:EvSentMention1"}}))
        .unwrap();
    let m4 = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(m4.text, "안녕하세요");
    // Follow-up in the tracked thread (without re-mentioning) IS delivered to the same thread!
    frame_tx
        .send(json!({"type":"inbound_event","deliveryId":"d-11","event":{"platform":"slack","kind":"message","eventType":"message","channelType":"channel","externalScopeId":"T1RPLY01","connectionId":"slack-T1RPLY01","channelId":"C1GEN001","threadId":"1700.106","messageId":"1700.107","senderId":"U2ALICE01","text":"follow up in thread","dedupKey":"slack:event:EvFollow1"}}))
        .unwrap();
    let m5 = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(m5.text, "follow up in thread");
    assert_eq!(m5.suggested_thread_id, m4.suggested_thread_id);
    assert!(post_rx.try_recv().is_err());

    mgr.shutdown().await;
}

#[tokio::test]
async fn managed_discord_e2e_oauth_autolink_dm_slash_interaction_outbox_notices_and_fallback() {
    let sent_outbounds = Arc::new(Mutex::new(Vec::<Value>::new()));
    let sent_notify = Arc::new(tokio::sync::Notify::new());
    let fail_mode = Arc::new(Mutex::new(Option::<(StatusCode, Value)>::None));
    let (ws_in_tx, ws_in_rx) = mpsc::unbounded_channel::<Value>();
    let ws_rx = Arc::new(tokio::sync::Mutex::new(Some(ws_in_rx)));

    let so = sent_outbounds.clone();
    let sn = sent_notify.clone();
    let fm = fail_mode.clone();
    let app = Router::new()
        .route(
            "/v1/channels/discord/oauth/init",
            post(|| async {
                Json(json!({
                    "authorizeUrl": "https://discord.com/oauth2/authorize?state=outer",
                    "stateJti": "jti-disc-e2e",
                    "expiresAt": 4_000_000_000u64,
                }))
            }),
        )
        .route(
            "/v1/channels/oauth/redeem",
            post(|| async {
                Json(json!({
                    "ok": true,
                    "handoff": {
                        "platform": "discord",
                        "connectionId": "discord-oauth",
                        "guildId": "G_LIVE_1",
                        "guildName": "Opencodex",
                        "authedUserId": "U_OWNER_99",
                        "authedUsername": "Jun",
                        "bindingVersion": 1,
                    }
                }))
            }),
        )
        .route("/v1/channels/oauth/ack", post(|| async { Json(json!({ "ok": true })) }))
        .route(
            "/v1/channels/discord/send",
            post(move |Json(body): Json<Value>| {
                let so = so.clone();
                let sn = sn.clone();
                let fm = fm.clone();
                async move {
                    so.lock().unwrap().push(body.clone());
                    sn.notify_waiters();
                    if let Some((status, err_body)) = fm.lock().unwrap().take() {
                        return (status, Json(err_body));
                    }
                    (StatusCode::OK, Json(json!({ "ok": true, "messageId": "d-msg-1" })))
                }
            }),
        )
        .route(
            "/v1/host/connect",
            get(move |ws: WebSocketUpgrade| {
                let ws_rx = ws_rx.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        let _ = socket
                            .send(AxumMsg::Text(
                                json!({ "type": "connected", "nodeId": "node-1", "accountId": "acct-1", "expiresAt": 4_000_000_000u64 }).to_string().into(),
                            ))
                            .await;
                        if let Some(mut rx) = ws_rx.lock().await.take() {
                            while let Some(frame) = rx.recv().await {
                                if socket
                                    .send(AxumMsg::Text(frame.to_string().into()))
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                        let _ = socket.next().await;
                    })
                }
            }),
        );

    let bridge_url = spawn_router(app).await;
    let dir = tempfile::tempdir().unwrap();
    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge_url)
        .with_outbox_flush_interval(Duration::from_millis(20));

    // 1. OAuth start + complete automatically links installer U_OWNER_99 -> "owner"
    let BotChannelResult::OAuthStart { oauth_start } = mgr
        .handle_op(
            BotChannelOp::StartOAuth {
                platform: ChannelPlatform::Discord,
                connection_id: None,
                target_bot_id: None,
                callback_origin: Some("manual".into()),
                client_surface: None,
            },
            test_ctx(),
        )
        .await
        .unwrap()
    else {
        panic!("expected OAuthStart");
    };
    let BotChannelResult::Connection {
        connection,
        linked_users,
    } = mgr
        .handle_op(
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Discord,
                state: oauth_start.state,
                handoff_code: "handoff-disc-1".into(),
            },
            test_ctx(),
        )
        .await
        .unwrap()
    else {
        panic!("expected Connection");
    };
    assert_eq!(connection.connection_id, "discord-G_LIVE_1");
    assert_eq!(linked_users.len(), 1);
    assert_eq!(linked_users[0].external_user_id, "U_OWNER_99");
    assert_eq!(linked_users[0].goat_account_id, "owner");
    assert_eq!(linked_users[0].display_name.as_deref(), Some("Jun"));

    let (sink, mut inbound_rx) = MockSink::new(Some(("jwt-1".into(), "node-1".into())));
    mgr.start(sink.clone());

    // 2. Managed Bot DM `/goat hello dm` with placeholder connectionId="discord-oauth" resolves
    //    discord-G_LIVE_1, strips `/goat`, and sends reply via `edit_interaction_original` + followup!
    ws_in_tx
        .send(json!({
            "type": "inbound_event",
            "deliveryId": "del-dm-1",
            "event": {
                "platform": "discord",
                "kind": "interaction",
                "externalScopeId": "user:U_OWNER_99",
                "isDirectMessage": true,
                "connectionId": "discord-oauth",
                "dedupKey": "discord:interaction:int-dm-1",
                "channelId": "dm-ch-99",
                "senderId": "U_OWNER_99",
                "senderName": "Jun",
                "text": "/goat hello dm",
                "interactionId": "int-dm-1",
                "interactionToken": "tok-dm-secret-0123456789",
                "applicationId": "app-1",
                "attachments": [],
                "receivedAt": 1_700_000_000u64,
            }
        }))
        .unwrap();

    let in1 = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(channel_body(&in1), "hello dm");
    assert!(in1.linked);

    let tid1 = ThreadId::new(in1.suggested_thread_id.clone());
    // Emit a >2000-char reply so chunk #0 edits @original and chunk #1 sends a followup!
    let long_reply = format!("{}\n\n{}", "A".repeat(1500), "B".repeat(1500));
    sink.emit_bot_reply(&tid1, 1, long_reply);

    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let notified = sent_notify.notified();
            if sent_outbounds.lock().unwrap().len() >= 2 {
                break;
            }
            notified.await;
        }
    })
    .await
    .unwrap();
    {
        let sent = sent_outbounds.lock().unwrap();
        assert_eq!(sent[0]["action"], json!("edit_interaction_original"));
        assert_eq!(sent[0]["externalScopeId"], json!("user:U_OWNER_99"));
        assert_eq!(sent[1]["action"], json!("send_interaction_followup"));
        assert_eq!(sent[1]["externalScopeId"], json!("user:U_OWNER_99"));
    }

    // 3. `/new fresh topic` creates a brand-new thread and resets notified_seq
    ws_in_tx
        .send(json!({
            "type": "inbound_event",
            "deliveryId": "del-dm-new",
            "event": {
                "platform": "discord",
                "kind": "interaction",
                "externalScopeId": "user:U_OWNER_99",
                "isDirectMessage": true,
                "connectionId": "discord-oauth",
                "dedupKey": "discord:interaction:int-dm-new",
                "channelId": "dm-ch-99",
                "senderId": "U_OWNER_99",
                "senderName": "Jun",
                "text": "/new fresh topic",
                "interactionId": "int-dm-new",
                "interactionToken": "tok-new-secret-0123456789",
                "applicationId": "app-1",
                "attachments": [],
                "receivedAt": 1_700_000_010u64,
            }
        }))
        .unwrap();
    let in2 = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(channel_body(&in2), "fresh topic");
    assert_ne!(in2.suggested_thread_id, in1.suggested_thread_id);
    assert!(in2.existing_thread_id.is_none());

    // 4. Unlinked guild user interaction receives AccountNotLinked notice via edit_interaction_original (never silent!)
    let before_unlinked = sent_outbounds.lock().unwrap().len();
    ws_in_tx
        .send(json!({
            "type": "inbound_event",
            "deliveryId": "del-unlinked-1",
            "event": {
                "platform": "discord",
                "kind": "interaction",
                "externalScopeId": "G_LIVE_1",
                "guildId": "G_LIVE_1",
                "isDirectMessage": false,
                "connectionId": "discord-oauth",
                "dedupKey": "discord:interaction:int-unlinked-1",
                "channelId": "ch-guild-1",
                "senderId": "U_UNLINKED_77",
                "senderName": "guest",
                "text": "/goat hi",
                "interactionId": "int-unlinked-1",
                "interactionToken": "tok-unlinked-0123456789ab",
                "applicationId": "app-1",
                "attachments": [],
                "receivedAt": 1_700_000_020u64,
            }
        }))
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let notified = sent_notify.notified();
            if sent_outbounds.lock().unwrap().len() > before_unlinked {
                break;
            }
            notified.await;
        }
    })
    .await
    .unwrap();
    {
        let sent = sent_outbounds.lock().unwrap();
        let notice = &sent[before_unlinked];
        assert_eq!(notice["action"], json!("edit_interaction_original"));
        assert!(
            notice["content"]
                .as_str()
                .unwrap_or_default()
                .contains("/link")
        );
    }

    // 5. Expired Discord webhook token (404 discord_upstream_error) in guild falls back to send_message
    let before_fallback = sent_outbounds.lock().unwrap().len();
    *fail_mode.lock().unwrap() = Some((
        StatusCode::NOT_FOUND,
        json!({
            "error": "discord_upstream_error",
            "upstreamStatus": 404,
            "upstreamCode": 10015,
            "detail": "Unknown Webhook"
        }),
    ));
    ws_in_tx
        .send(json!({
            "type": "inbound_event",
            "deliveryId": "del-expired-1",
            "event": {
                "platform": "discord",
                "kind": "interaction",
                "externalScopeId": "G_LIVE_1",
                "guildId": "G_LIVE_1",
                "isDirectMessage": false,
                "connectionId": "discord-oauth",
                "dedupKey": "discord:interaction:int-exp-1",
                "channelId": "ch-guild-1",
                "senderId": "U_UNLINKED_77",
                "senderName": "guest",
                "text": "/goat expired check",
                "interactionId": "int-exp-1",
                "interactionToken": "tok-expired-secret-012345",
                "applicationId": "app-1",
                "attachments": [],
                "receivedAt": 1_700_000_030u64,
            }
        }))
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let notified = sent_notify.notified();
            if sent_outbounds.lock().unwrap().len() >= before_fallback + 2 {
                break;
            }
            notified.await;
        }
    })
    .await
    .unwrap();
    {
        let sent = sent_outbounds.lock().unwrap();
        assert_eq!(
            sent[before_fallback]["action"],
            json!("edit_interaction_original")
        );
        assert_eq!(sent[before_fallback + 1]["guildId"], json!("G_LIVE_1"));
        assert_eq!(sent[before_fallback + 1]["channelId"], json!("ch-guild-1"));
    }

    mgr.shutdown().await;
}

#[tokio::test]
async fn hub_connector_reuses_the_local_ledger_and_rejects_a_changed_destination() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _rx) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), api, None, "http://127.0.0.1:1");
    let cid = "original";
    mgr.handle_op(
        BotChannelOp::ConfigureByob {
            platform: ChannelPlatform::Discord,
            connection_id: Some(cid.into()),
            enabled: true,
            auth_mode: Some(ChannelAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: None,
            channel_scope: Some(ChannelScope::All),
            allowed_scope_ids: None,
            bot_bindings: None,
            credentials: Some(ChannelCredentialsInput {
                bot_token: Some(SecretPlaintext::new("fixture-only")),
                ..Default::default()
            }),
        },
        test_ctx(),
    )
    .await
    .unwrap();
    let id = ThreadId::new("thr_discord_original");
    let store = mgr.discord().store();
    let bridge = mgr.supervisor();
    assert!(bridge.channel_route(&id).is_err());
    store
        .insert_or_get_conversation(&crate::discord::config_store::DiscordConversation {
            connection_id: cid.into(),
            conversation_key: "original-chat".into(),
            thread_id: id.to_string(),
            pinned_bot_id: None,
            guild_id: Some("guild".into()),
            channel_id: "original-destination".into(),
            discord_thread_id: None,
            notified_seq: 7,
            created_at_ms: now_ms(),
        })
        .unwrap();
    let line = crate::slack_agent::ReplyLine {
        text: "one".into(),
        is_result: true,
        run_id: None,
    };
    let route = bridge.channel_route(&id).unwrap();
    let mut other = route.clone();
    other.conversation = "wrong-chat".into();
    assert!(
        bridge
            .queue_hub_reply(&id, &other, 8, &line, None)
            .await
            .is_err()
    );
    assert!(store.list_outbox(cid).unwrap().is_empty());
    bridge
        .queue_hub_reply(&id, &route, 8, &line, None)
        .await
        .unwrap();
    let rows = store.list_outbox(cid).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].channel_id, "original-destination");
    assert_eq!(rows[0].idempotency_key, "reply:thr_discord_original:8#0");
    let lease = rows[0].lease_seq;
    assert_eq!(
        store
            .claim_due_outbox(cid, lease, now_ms(), 1)
            .unwrap()
            .len(),
        1
    );
    store
        .mark_outbox_ambiguous(&rows[0].outbox_id, lease, "lost ack", &[], now_ms())
        .unwrap();
    assert!(
        bridge
            .queue_hub_reply(&id, &route, 8, &line, None)
            .await
            .is_err()
    );
    assert_eq!(bridge.channel_route(&id).unwrap().notified_seq, 8);
    assert!(
        store
            .claim_due_outbox(cid, lease, now_ms(), 1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.list_outbox(cid).unwrap().len(), 1);
    mgr.shutdown().await;
}

#[tokio::test]
async fn channel_tools_route_managed_reads_and_writes_through_the_authenticated_bridge() {
    let app = Router::new().fallback(post(|uri:Uri, headers:HeaderMap,Json(body):Json<Value>|async move {
        assert_eq!(headers["authorization"], "Bearer test-credential");
        assert_eq!(headers["x-goat-node-id"], "test-host");
        let args = &body["args"];
        assert!(args.get("clientRequestId").is_none());
        let op = body["operation"].as_str().unwrap();
        let result = match uri.path() {
            "/v1/channels/discord/tools" => {
                assert_eq!(body["connectionId"], "discord-123456789012345678");
                assert_eq!(body["externalScopeId"], "123456789012345678");
                match op {
                    "guild_info" => json!({"id":"123456789012345678","name":"Guild"}),
                    "channel_info" => json!({"id":"234567890123456789","type":0,"guild_id":"123456789012345678"}),
                    "send" => {
                        assert_eq!(args["channelId"], "234567890123456789");
                        assert_eq!(args["text"], "hello");
                        json!({"id":"345678901234567890"})
                    }
                    _=>panic!("unexpected Discord operation"),
                }
            }
            "/v1/channels/telegram/tools" => {
                assert_eq!(body["connectionId"],"telegram--42");
                assert_eq!(body["externalScopeId"],"-42");
                match op {
                    "chat_info" => json!({"id":-42,"type":"group","title":"Team"}),
                    "send" => {
                        assert_eq!(args["text"],"hello");
                        assert_eq!(args["replyToMessageId"],42);
                        json!({"message_id":43})
                    }
                    _=>panic!("unexpected Telegram operation"),
                }
            }
            _=>panic!("unexpected route"),
        };
        Json(json!({"result":result}))
    }));
    let url = spawn_router(app).await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = build_mgr(dir.path(), RecordingDiscordApi::new("").0, None, &url);
    let (sink, _inbound) = MockSink::new(Some(("test-credential".into(), "test-host".into())));
    mgr.start(sink);
    mgr.discord()
        .complete_oauth_managed(DiscordCompleteOAuthRequest {
            connection_id: "discord-123456789012345678".into(),
            guild_id: "123456789012345678".into(),
            guild_name: None,
            bot_user_id: None,
            bot_handle: None,
            target_bot_id: None,
            linked_external_user_id: None,
            linked_external_username: None,
            linked_goat_account_id: None,
            now_ms: 1,
        })
        .unwrap();
    mgr.telegram()
        .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
            connection_id: Some("telegram--42".into()),
            chat_id: "-42".into(),
            chat_title: None,
            bot_id: None,
            bot_username: None,
            target_bot_id: None,
            linked_external_user_id: None,
            linked_goat_account_id: None,
            now_ms: 1,
        })
        .unwrap();
    assert!(mgr.discord_tools().gate().connected && mgr.telegram_tools().gate().connected);
    let rule = crate::agent_rule::workspace_session_rule(None, Some(&mgr)).unwrap();
    assert!(rule.contains("discord.*") && rule.contains("telegram.*"));
    // The provenance note names a read tool only for a room this connection serves.
    let room = |guild_id, thread_id| {
        let room = crate::discord::tools::RoomRef {
            connection_id: "discord-123456789012345678",
            guild_id,
            channel_id: "234567890123456789",
            thread_id,
        };
        mgr.discord_tools().read_tools(&room, true)
    };
    let own = Some("123456789012345678");
    assert_eq!(room(own, None), ["discord.history", "discord.channel_info"]);
    assert_eq!(
        room(own, Some("345678901234567891")),
        [
            "discord.thread_read",
            "discord.history",
            "discord.channel_info"
        ]
    );
    assert!(room(Some("999999999999999999"), None).is_empty());
    assert!(room(None, None).is_empty(), "a managed bot reads no DM");
    let chat = |id, history| {
        mgr.telegram_tools()
            .read_tools("telegram--42", id, None, history)
    };
    assert_eq!(
        chat("-42", true),
        ["telegram.history", "telegram.chat_info"]
    );
    assert_eq!(chat("-42", false), ["telegram.chat_info"]);
    assert!(chat("-43", true).is_empty());
    let discord = mgr
        .discord_tools()
        .run(true, "discord.guild_info", json!({}))
        .await
        .unwrap();
    assert!(discord["untrustedData"].as_str().unwrap().contains("Guild"));
    let telegram = mgr
        .telegram_tools()
        .run(true, "telegram.chat_info", json!({"chatId":"-42"}))
        .await
        .unwrap();
    assert!(telegram["untrustedData"].as_str().unwrap().contains("Team"));
    let sent = mgr
        .discord_tools()
        .run(
            true,
            "discord.send",
            json!({"channelId":"234567890123456789","text":"hello","clientRequestId":"send"}),
        )
        .await
        .unwrap();
    assert_eq!(sent["messageIds"][0], "345678901234567890");
    let reply = mgr
        .telegram_tools()
        .run(
            true,
            "telegram.reply",
            json!({"chatId":"-42","text":"hello","replyToMessageId":42,"clientRequestId":"reply"}),
        )
        .await
        .unwrap();
    assert_eq!(reply["messageId"], 43);
    mgr.shutdown().await;
}

#[tokio::test]
async fn managed_telegram_frames_never_authorize_a_byob_bot_with_the_same_id() {
    let dir = tempfile::tempdir().unwrap();
    let api = spawn_router(Router::new().fallback(get(|| async {
        Json(json!({"ok":true,"result":{"id":71,"is_bot":true,"username":"local","first_name":"Test"}}))
    }))).await;
    let mgr = build_mgr(
        dir.path(),
        RecordingDiscordApi::new("").0,
        Some(api),
        "http://127.0.0.1:1",
    );
    let byob = |id: &str| crate::telegram::TelegramConfigureByobRequest {
        connection_id: Some(id.to_owned()),
        enabled: true,
        auth_mode: Some(ChannelAuthMode::Workspace),
        credentials: Some(ChannelCredentialsInput {
            bot_token: Some(SecretPlaintext::new("71:fake")),
            ..Default::default()
        }),
        ..Default::default()
    };
    mgr.telegram()
        .configure_byob(byob("telegram-managed"))
        .await
        .unwrap();
    mgr.telegram()
        .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
            connection_id: Some("telegram--42".into()),
            chat_id: "-42".into(),
            chat_title: Some("Team".into()),
            bot_id: None,
            bot_username: None,
            target_bot_id: None,
            linked_external_user_id: Some("7".into()),
            linked_goat_account_id: Some("owner".into()),
            now_ms: 1,
        })
        .unwrap();
    let (sink, mut inbox) = MockSink::new(None);
    let sink: Arc<dyn UnifiedChannelInboundSink> = sink;
    let frame = |id: &str, chat: &str, n: i64| {
        json!({"connectionId":id,"externalScopeId":chat,"channelId":chat,
        "senderId":"7","messageId":n.to_string(),"updateId":n,"text":"managed only"})
    };
    let supervisor = mgr.supervisor();
    supervisor
        .test_telegram_frame(&sink, frame("telegram-managed", "-42", 1))
        .await
        .unwrap();
    let delivered = inbox.try_recv().unwrap();
    assert_eq!(delivered.connection_id, "telegram--42");
    assert_eq!(channel_body(&delivered), "managed only");
    for (id, chat) in [("telegram--42", "-43"), ("unknown", "-42")] {
        supervisor
            .test_telegram_frame(&sink, frame(id, chat, 2))
            .await
            .unwrap();
        assert!(inbox.try_recv().is_err());
    }
    // Replacing the real binding must also fence delayed frames using its former ID.
    mgr.telegram()
        .configure_byob(byob("telegram--42"))
        .await
        .unwrap();
    for id in ["telegram-managed", "telegram--42"] {
        supervisor
            .test_telegram_frame(&sink, frame(id, "-42", 3))
            .await
            .unwrap();
        assert!(inbox.try_recv().is_err());
        let tools = mgr.telegram_tools();
        for (path, args) in [
            (
                "telegram.history",
                json!({"connectionId":id,"chatId":"-42"}),
            ),
            (
                "telegram.send",
                json!({"connectionId":id,"chatId":"-42","text":"no","clientRequestId":"k"}),
            ),
            (
                "telegram.upload",
                json!({"connectionId":id,"chatId":"-42","path":"must-not-read","clientRequestId":"u"}),
            ),
        ] {
            assert_eq!(
                tools.run(true, path, args).await.unwrap_err().code,
                "telegram_not_in_scope"
            );
        }
    }
}

#[tokio::test]
async fn telegram_app_event_retry_preserves_admission_and_plain_text() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = build_mgr(
        dir.path(),
        RecordingDiscordApi::new("").0,
        None,
        "http://127.0.0.1:1",
    );
    mgr.telegram()
        .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
            connection_id: Some("telegram-7".into()),
            chat_id: "7".into(),
            chat_title: Some("Direct".into()),
            bot_id: None,
            bot_username: None,
            target_bot_id: None,
            linked_external_user_id: Some("7".into()),
            linked_goat_account_id: Some("owner".into()),
            now_ms: 1,
        })
        .unwrap();
    let app_events = Arc::new(RecordingAppEventSink::default());
    app_events.fail.store(true, Ordering::SeqCst);
    mgr.set_app_event_sink(app_events.clone());
    let (sink, mut inbox) = MockSink::new(None);
    let sink: Arc<dyn UnifiedChannelInboundSink> = sink;
    let frame = |update_id: i64| {
        json!({"connectionId":"telegram-managed","externalScopeId":"7","channelId":"7",
            "chatTitle":"Direct","threadId":9,"senderId":"7","messageId":"88",
            "updateId":update_id,"text":"plain message"})
    };

    let error = mgr
        .supervisor()
        .test_telegram_frame(&sink, frame(41))
        .await
        .unwrap_err();
    assert!(error.contains("retry"));
    assert_eq!(channel_body(&inbox.try_recv().unwrap()), "plain message");
    assert!(
        !mgr.telegram()
            .store()
            .is_duplicate_event("telegram-7", Some(41), None, now_ms())
            .unwrap()
    );
    assert!(app_events.snapshot().is_empty());

    app_events.fail.store(false, Ordering::SeqCst);
    mgr.supervisor()
        .test_telegram_frame(&sink, frame(41))
        .await
        .unwrap();
    assert!(
        mgr.telegram()
            .store()
            .is_duplicate_event("telegram-7", Some(41), None, now_ms())
            .unwrap()
    );
    assert_eq!(channel_body(&inbox.try_recv().unwrap()), "plain message");
    let events = app_events.snapshot();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].provider, AppEventProvider::Telegram);
    assert_eq!(events[0].account_id.as_deref(), Some("owner"));
    assert_eq!(events[0].event_type, "message.direct");
    assert_eq!(events[0].text, "plain message");
    assert_eq!(events[0].dedup_key, "telegram:telegram-7:41");
    assert_eq!(
        events[0].payload,
        json!({"chatId":"7","chatTitle":"Direct","messageThreadId":9,
            "senderId":"7","text":"plain message","isDirect":true})
    );

    let mut callback = frame(42);
    callback["callbackQueryId"] = json!("cb-42");
    mgr.supervisor()
        .test_telegram_frame(&sink, callback)
        .await
        .unwrap();
    assert!(inbox.try_recv().is_ok());
    assert_eq!(app_events.snapshot().len(), 1);
    assert_eq!(app_events.attempts.load(Ordering::SeqCst), 2);
}

#[path = "hub_ingress_tests.rs"]
mod hub_ingress;

#[path = "unified_live_progress_tests.rs"]
mod live_progress;

#[path = "unified_live_discord_tests.rs"]
mod live_discord;

#[path = "unified_album_tests.rs"]
mod album;
