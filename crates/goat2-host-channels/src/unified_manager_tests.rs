use super::*;
use crate::discord::{
    DiscordApiClient, DiscordBotIdentity, DiscordGatewayBotInfo, DiscordOutboundFile,
    DiscordRestError, DiscordSendMessageRequest, SecretToken, SendOutcome,
};
use crate::telegram::TelegramBotApiClient;
use crate::unified_runtime::{UnifiedChannelInboundSink, UnifiedInboundMessage};
use axum::{
    Json, Router,
    extract::ws::{Message as AxumMsg, WebSocketUpgrade},
    http::{HeaderMap, StatusCode, Uri},
    routing::{any, get, post},
};
use futures_util::StreamExt as _;
use goat2_contracts::{
    ChannelAuthMode, ChannelCredentialsInput, ChannelScope, RuntimeMode, SecretPlaintext, ThreadId,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::mpsc;

const TEST_TIMEOUT: Duration = Duration::from_secs(5);

struct RecordingDiscordApi {
    gateway_url: String,
    sent_tx: mpsc::UnboundedSender<DiscordSendMessageRequest>,
}

impl RecordingDiscordApi {
    fn new(url: impl Into<String>) -> (Self, mpsc::UnboundedReceiver<DiscordSendMessageRequest>) {
        let (sent_tx, sent_rx) = mpsc::unbounded_channel();
        (Self { gateway_url: url.into(), sent_tx }, sent_rx)
    }
}

#[async_trait]
impl DiscordApiClient for RecordingDiscordApi {
    async fn verify_bot_token(&self, _: &SecretToken) -> Result<DiscordBotIdentity, DiscordRestError> {
        Ok(DiscordBotIdentity { bot_user_id: "9001".into(), username: "GoatDiscord".into(), discriminator: None, global_name: None })
    }
    async fn get_gateway_bot(&self, _: &SecretToken) -> Result<DiscordGatewayBotInfo, DiscordRestError> {
        Ok(DiscordGatewayBotInfo { url: self.gateway_url.clone(), shards: 1, session_start_limit: None })
    }
    async fn list_guild_channels(&self, _: &SecretToken, _: &str) -> Result<Vec<ChannelScopeOption>, DiscordRestError> {
        Ok(vec![ChannelScopeOption { id: "C1".into(), name: "general".into(), is_private: false, is_member: true, kind: Some("text".into()) }])
    }
    async fn send_message(&self, _: &SecretToken, req: &DiscordSendMessageRequest) -> SendOutcome {
        let _ = self.sent_tx.send(req.clone());
        SendOutcome::Delivered { message_id: "m1".into() }
    }
    async fn send_message_with_file(&self, _: &SecretToken, _: &str, _: Option<&str>, _: Option<&str>, _: &DiscordOutboundFile) -> SendOutcome { SendOutcome::Delivered { message_id: "m2".into() } }
    async fn send_interaction_followup_with_file(&self, _: &str, _: &str, _: Option<&str>, _: &DiscordOutboundFile) -> SendOutcome { SendOutcome::Delivered { message_id: "m3".into() } }
    async fn trigger_typing(&self, _: &SecretToken, _: &str) -> Result<(), DiscordRestError> { Ok(()) }
    async fn add_reaction(&self, _: &SecretToken, _: &str, _: &str, _: &str) -> Result<(), DiscordRestError> { Ok(()) }
    async fn remove_own_reaction(&self, _: &SecretToken, _: &str, _: &str, _: &str) -> Result<(), DiscordRestError> { Ok(()) }
}

struct MockSink {
    inbound_tx: mpsc::UnboundedSender<UnifiedInboundMessage>,
    updates_rx: Mutex<Option<mpsc::UnboundedReceiver<ThreadId>>>,
    updates_tx: mpsc::UnboundedSender<ThreadId>,
    replies: Mutex<BTreeMap<String, Vec<(u64, String)>>>,
    creds: Option<(String, String)>,
}

impl MockSink {
    fn new(creds: Option<(String, String)>) -> (Arc<Self>, mpsc::UnboundedReceiver<UnifiedInboundMessage>) {
        let (inbound_tx, inbound_rx) = mpsc::unbounded_channel();
        let (updates_tx, updates_rx) = mpsc::unbounded_channel();
        (Arc::new(Self { inbound_tx, updates_rx: Mutex::new(Some(updates_rx)), updates_tx, replies: Mutex::new(BTreeMap::new()), creds }), inbound_rx)
    }
    fn emit_bot_reply(&self, tid: &ThreadId, seq: u64, text: impl Into<String>) {
        self.replies.lock().unwrap().entry(tid.as_str().to_owned()).or_default().push((seq, text.into()));
        let _ = self.updates_tx.send(tid.clone());
    }
}

#[async_trait]
impl UnifiedChannelInboundSink for MockSink {
    async fn deliver_inbound(&self, msg: UnifiedInboundMessage) -> Result<ThreadId, String> {
        let tid = ThreadId::new(msg.existing_thread_id.clone().unwrap_or_else(|| msg.suggested_thread_id.clone()));
        let _ = self.inbound_tx.send(msg);
        Ok(tid)
    }
    fn subscribe_thread_updates(&self) -> Option<mpsc::UnboundedReceiver<ThreadId>> { self.updates_rx.lock().unwrap().take() }
    async fn read_thread_replies(&self, tid: &ThreadId, after: u64) -> Result<(Vec<(u64, String)>, u64), String> {
        let g = self.replies.lock().unwrap();
        let rows: Vec<_> = g.get(tid.as_str()).into_iter().flatten().filter(|(s, _)| *s > after).cloned().collect();
        let last = rows.last().map_or(after, |(s, _)| *s);
        Ok((rows, last))
    }
    fn entitlement_credentials(&self) -> Option<(String, String)> { self.creds.clone() }
}

async fn spawn_router(app: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { let _ = axum::serve(l, app).await; });
    format!("http://{addr}")
}

fn test_ctx() -> ChannelOpContext {
    ChannelOpContext {
        entitlement_jwt: Some("jwt-1".into()), node_id: Some("node-1".into()),
        local_host_base_url: Some("http://127.0.0.1:4242".into()), holder_machine_id: Some("m1".into()), slack_bridge: None,
    }
}

fn build_mgr(dir: &std::path::Path, d_api: RecordingDiscordApi, tg_url: Option<String>, bridge_url: &str) -> UnifiedBotChannelsManager {
    let (sd, td) = (dir.join("channels/slack"), dir.join("channels/telegram"));
    let mut tg = TelegramChannelManager::open_at(&td, td.join("secrets"), Arc::new(InMemoryControlLeaseBackend::new())).unwrap();
    if let Some(u) = tg_url { tg = tg.with_api_client(TelegramBotApiClient::new(u)); }
    UnifiedBotChannelsManager::with_parts(
        Arc::new(SlackChannelManager::open_at(&sd, sd.join("secrets"), Arc::new(InMemoryControlLeaseBackend::new())).unwrap()),
        Arc::new(SlackOAuthTokenStore::open(sd.join("secrets")).unwrap()),
        Arc::new(DiscordChannelManager::open_at(dir, dir.join("channels/discord/secrets"), Arc::new(d_api), Arc::new(InMemoryDiscordLeaseBackend::new())).unwrap()),
        Arc::new(tg),
        Arc::new(PendingChannelOAuthStore::default()),
        BridgeHttpClient::new(BridgeClientConfig::from_base_url(bridge_url).unwrap()).unwrap(),
        dir.to_path_buf(),
    )
}

async fn make_standard_mgr(
    dir: &std::path::Path, fail_unbind: Arc<AtomicBool>, slack_invalid: Arc<AtomicBool>, slack_hits: Arc<AtomicUsize>,
) -> UnifiedBotChannelsManager {
    let b_app = Router::new().fallback(post(move |uri: Uri, Json(b): Json<Value>| {
        let fail = fail_unbind.clone();
        async move {
            match uri.path() {
                "/v1/channels/slack/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://slack.com/oauth/v2/authorize","expiresAt":1_900_000_000u64}))),
                "/v1/channels/discord/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://discord.com/oauth2/authorize","expiresAt":1_900_000_000u64}))),
                "/v1/channels/telegram/deeplink/start" => (StatusCode::OK, Json(json!({"deepLinkUrl":"https://t.me/GoatBot?start=n1","nonce":"n1","expiresAt":1_900_000_000u64}))),
                "/v1/channels/oauth/redeem" if b["handoffCode"].as_str().unwrap_or("").starts_with("slack-") => {
                    let (team, name) = if b["handoffCode"] == "slack-2" { ("T2BETA02", "Beta") } else { ("T1ACME01", "Acme") };
                    (StatusCode::OK, Json(json!({"handoff":{"platform":"slack","connectionId":"","teamId":team,"teamName":name,"botUserId":"U1BOT001","botToken":"xoxb-CANARY","refreshToken":"xoxe-CANARY","expiresIn":3600,"scope":"chat:write"}})))
                }
                "/v1/channels/oauth/redeem" if b["handoffCode"].as_str() == Some("tg-verified-code") => {
                    (StatusCode::OK, Json(json!({"handoff":{"platform":"telegram","connectionId":"tg-managed","chatId":"10042","telegramUserId":"55001","chatTitle":"Ops","botId":"777","botUsername":"GoatTgBot"}})))
                }
                "/v1/channels/oauth/redeem" if b["handoffCode"].as_str().unwrap_or("").starts_with("disc-") => {
                    (StatusCode::OK, Json(json!({"handoff":{"platform":"discord","connectionId":"","guildId":"G_42","guildName":"Acme Guild","botUserId":"D_BOT"}})))
                }
                "/v1/channels/oauth/redeem" => (StatusCode::NOT_FOUND, Json(json!({"error":"handoff_not_found","message":"unverified handoff"}))),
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

async fn start_oauth(mgr: &UnifiedBotChannelsManager, p: ChannelPlatform, cid: Option<&str>, bot: Option<&str>, cb: Option<&str>, ctx: &ChannelOpContext) -> String {
    let BotChannelResult::OAuthStart { oauth_start } = mgr.handle_op(BotChannelOp::StartOAuth {
        platform: p, connection_id: cid.map(str::to_owned), target_bot_id: bot.map(BotId::new),
        callback_origin: cb.map(str::to_owned), client_surface: None,
    }, ctx.clone()).await.unwrap() else { panic!() };
    oauth_start.state
}

#[tokio::test]
async fn unified_multi_platform_lifecycle_oauth_and_failsafe_remove() {
    let dir = tempfile::tempdir().unwrap();
    let (fail_unbind, slack_invalid, slack_hits) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    let mgr = make_standard_mgr(dir.path(), fail_unbind.clone(), slack_invalid, slack_hits.clone()).await;
    let ctx = test_ctx();
    assert!(matches!(mgr.handle_op(BotChannelOp::StartOAuth { platform: ChannelPlatform::Slack, connection_id: None, target_bot_id: None, callback_origin: None, client_surface: None }, ChannelOpContext::default()).await, Err(UnifiedChannelError::NotAllowed(_))));

    let s1 = start_oauth(&mgr, ChannelPlatform::Slack, None, Some("goat"), None, &ctx).await;
    assert_eq!(mgr.complete_loopback_callback(Some(&s1), Some("slack-1"), Some("slack"), ctx.clone()).await.unwrap(), "Slack (Acme)");
    let s2 = start_oauth(&mgr, ChannelPlatform::Slack, None, None, Some("manual"), &ctx).await;
    mgr.handle_op(BotChannelOp::CompleteOAuth { platform: ChannelPlatform::Slack, state: s2, handoff_code: SecretPlaintext::new("slack-2") }, ctx.clone()).await.unwrap();
    let d1 = start_oauth(&mgr, ChannelPlatform::Discord, None, None, None, &ctx).await;
    assert_eq!(mgr.complete_loopback_callback(Some(&d1), Some("disc-1"), None, ctx.clone()).await.unwrap(), "Discord (Acme Guild)");

    let tg_s = start_oauth(&mgr, ChannelPlatform::Telegram, Some("tg-managed"), Some("goat"), None, &ctx).await;
    let BotChannelResult::Connection { connection: tg_c, linked_users: tg_l } = mgr.handle_op(BotChannelOp::CompleteOAuth {
        platform: ChannelPlatform::Telegram, state: tg_s, handoff_code: SecretPlaintext::new("tg-verified-code"),
    }, ctx.clone()).await.unwrap() else { panic!() };
    assert_eq!((tg_c.external_scope_id.as_deref(), tg_l.len(), tg_l[0].external_user_id.as_str()), (Some("10042"), 1, "55001"));

    mgr.handle_op(BotChannelOp::ConfigureByob {
        platform: ChannelPlatform::Telegram, connection_id: Some("tg-1".into()), enabled: true,
        auth_mode: Some(ChannelAuthMode::Linked), unlinked_runtime_mode_ceiling: None,
        channel_scope: Some(ChannelScope::All), allowed_scope_ids: None, bot_bindings: None,
        credentials: Some(ChannelCredentialsInput { bot_token: Some(SecretPlaintext::new("123456:ABCDEF_CANARY")), ..Default::default() }),
    }, ctx.clone()).await.unwrap();
    let BotChannelResult::Connections { connections } = mgr.handle_op(BotChannelOp::ListConnections { platform: None }, ctx.clone()).await.unwrap() else { panic!() };
    assert_eq!(connections.len(), 5);

    let BotChannelResult::Connection { connection: upd, .. } = mgr.handle_op(BotChannelOp::UpdateRouting {
        platform: ChannelPlatform::Slack, connection_id: "slack-T1ACME01".into(), enabled: Some(true),
        auth_mode: Some(ChannelAuthMode::Workspace), unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
        channel_scope: Some(ChannelScope::Listed), allowed_scope_ids: Some(vec!["C1".into()]), bot_bindings: None,
    }, ctx.clone()).await.unwrap() else { panic!() };
    assert_eq!(upd.auth_mode, ChannelAuthMode::Workspace);

    let BotChannelResult::Ping { ping, .. } = mgr.handle_op(BotChannelOp::TestPing { platform: ChannelPlatform::Slack, connection_id: "slack-T1ACME01".into() }, ctx.clone()).await.unwrap() else { panic!() };
    assert!(ping.ok && slack_hits.load(Ordering::SeqCst) == 1);
    mgr.handle_op(BotChannelOp::Reconnect { platform: ChannelPlatform::Discord, connection_id: "discord-G_42".into() }, ctx.clone()).await.unwrap();
    let BotChannelResult::Scopes { scopes } = mgr.handle_op(BotChannelOp::ListScopes { platform: ChannelPlatform::Telegram, connection_id: "tg-managed".into() }, ctx.clone()).await.unwrap() else { panic!() };
    assert!(!scopes.is_empty());

    for (p, id) in [(ChannelPlatform::Slack, "slack-T1ACME01"), (ChannelPlatform::Discord, "discord-G_42"), (ChannelPlatform::Telegram, "tg-1")] {
        let BotChannelResult::LinkCode { link_code } = mgr.handle_op(BotChannelOp::IssueLinkCode { platform: p, connection_id: id.into() }, ctx.clone()).await.unwrap() else { panic!() };
        assert!(!link_code.code.is_empty());
        mgr.handle_op(BotChannelOp::UnlinkUser { platform: p, connection_id: id.into(), external_user_id: "U9".into() }, ctx.clone()).await.unwrap();
    }
    let BotChannelResult::Connection { connection: disc, .. } = mgr.handle_op(BotChannelOp::Disconnect { platform: ChannelPlatform::Telegram, connection_id: "tg-1".into() }, ctx.clone()).await.unwrap() else { panic!() };
    assert!(!disc.enabled);

    fail_unbind.store(true, Ordering::SeqCst);
    for (p, id) in [(ChannelPlatform::Discord, "discord-G_42"), (ChannelPlatform::Slack, "slack-T1ACME01"), (ChannelPlatform::Telegram, "tg-managed")] {
        let BotChannelResult::Removed { remote_revoke_warning, .. } = mgr.handle_op(BotChannelOp::RemoveConnection { platform: p, connection_id: id.into() }, ctx.clone()).await.unwrap() else { panic!() };
        assert!(remote_revoke_warning.is_some());
    }
    assert!(mgr.discord().get_connection("discord-G_42").unwrap().is_none());
    assert!(mgr.slack_oauth().load("slack-T1ACME01").unwrap().is_none());
    assert!(mgr.telegram().get_connection("tg-managed").unwrap().is_none());
}

#[tokio::test]
async fn forged_telegram_json_handoff_is_rejected_with_zero_writes() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = make_standard_mgr(dir.path(), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0))).await;
    let ctx = test_ctx();
    let state = start_oauth(&mgr, ChannelPlatform::Telegram, Some("tg-forged"), Some("goat"), None, &ctx).await;

    let err = mgr.handle_op(BotChannelOp::CompleteOAuth {
        platform: ChannelPlatform::Telegram, state,
        handoff_code: SecretPlaintext::new(r#"{"chatId":"999","externalUserId":"888"}"#),
    }, ctx).await.expect_err("forged Telegram JSON handoff MUST be rejected");
    assert!(matches!(err, UnifiedChannelError::Upstream(_)));
    assert!(mgr.telegram().list_connections().unwrap().is_empty());
    assert!(mgr.telegram().store().list_linked_users("tg-forged").unwrap().is_empty());
}

#[tokio::test]
async fn slack_test_ping_probes_auth_test_and_fails_on_invalid_auth() {
    let dir = tempfile::tempdir().unwrap();
    let (slack_invalid, slack_hits) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    let mgr = make_standard_mgr(dir.path(), Arc::new(AtomicBool::new(false)), slack_invalid.clone(), slack_hits.clone()).await;
    let ctx = test_ctx();
    let st = start_oauth(&mgr, ChannelPlatform::Slack, None, None, None, &ctx).await;
    mgr.handle_op(BotChannelOp::CompleteOAuth { platform: ChannelPlatform::Slack, state: st, handoff_code: SecretPlaintext::new("slack-1") }, ctx.clone()).await.unwrap();

    let BotChannelResult::Ping { ping: ok, .. } = mgr.handle_op(BotChannelOp::TestPing { platform: ChannelPlatform::Slack, connection_id: "slack-T1ACME01".into() }, ctx.clone()).await.unwrap() else { panic!() };
    assert!(ok.ok && ok.ready && ok.external_scope_id.as_deref() == Some("T1ACME01") && ok.bot_handle.as_deref() == Some("U1BOT001"));
    assert_eq!(slack_hits.load(Ordering::SeqCst), 1);

    slack_invalid.store(true, Ordering::SeqCst);
    let BotChannelResult::Ping { ping: bad, .. } = mgr.handle_op(BotChannelOp::TestPing { platform: ChannelPlatform::Slack, connection_id: "slack-T1ACME01".into() }, ctx.clone()).await.unwrap() else { panic!() };
    assert!(!bad.ok && !bad.ready && bad.status == ChannelConnectionStatus::Error && bad.message.contains("invalid_auth") && !bad.message.contains("xoxb-CANARY"));
    assert_eq!(slack_hits.load(Ordering::SeqCst), 2);

    mgr.slack_oauth().remove("slack-T1ACME01").unwrap();
    let BotChannelResult::Ping { ping: missing, .. } = mgr.handle_op(BotChannelOp::TestPing { platform: ChannelPlatform::Slack, connection_id: "slack-T1ACME01".into() }, ctx).await.unwrap() else { panic!() };
    assert!(!missing.ok && !missing.ready && missing.status == ChannelConnectionStatus::Error && slack_hits.load(Ordering::SeqCst) == 2);
}

#[tokio::test]
async fn byob_discord_gateway_e2e_inbound_and_outbox_flush() {
    let dir = tempfile::tempdir().unwrap();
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
    let (d_api, mut sent_rx) = RecordingDiscordApi::new(gw_ws);
    let mgr = build_mgr(dir.path(), d_api, None, "http://127.0.0.1:1").with_outbox_flush_interval(Duration::from_millis(25));
    let ctx = test_ctx();

    mgr.handle_op(BotChannelOp::ConfigureByob {
        platform: ChannelPlatform::Discord, connection_id: Some("disc-byob".into()), enabled: true,
        auth_mode: Some(ChannelAuthMode::Workspace), unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
        channel_scope: Some(ChannelScope::All), allowed_scope_ids: None, bot_bindings: None,
        credentials: Some(ChannelCredentialsInput { bot_token: Some(SecretPlaintext::new("discord-byob-CANARY")), ..Default::default() }),
    }, ctx.clone()).await.unwrap();

    let (sink, mut inbound_rx) = MockSink::new(None);
    mgr.start(sink.clone());

    let msg = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv()).await.unwrap().unwrap();
    assert_eq!((msg.platform, msg.connection_id.as_str(), msg.text.as_str(), msg.sender_id.as_str()), (ChannelPlatform::Discord, "disc-byob", "hello from discord gateway", "U777"));

    sink.emit_bot_reply(&ThreadId::new(msg.suggested_thread_id), 10, "reply back to discord");
    let sent = tokio::time::timeout(TEST_TIMEOUT, sent_rx.recv()).await.unwrap().unwrap();
    assert_eq!((sent.channel_id.as_str(), sent.content.as_str()), ("CH200", "reply back to discord"));

    mgr.handle_op(BotChannelOp::Disconnect { platform: ChannelPlatform::Discord, connection_id: "disc-byob".into() }, ctx).await.unwrap();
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

    mgr.handle_op(BotChannelOp::ConfigureByob {
        platform: ChannelPlatform::Telegram, connection_id: Some("tg-byob".into()), enabled: true,
        auth_mode: Some(ChannelAuthMode::Workspace), unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
        channel_scope: Some(ChannelScope::All), allowed_scope_ids: None, bot_bindings: None,
        credentials: Some(ChannelCredentialsInput { bot_token: Some(SecretPlaintext::new("123456:TG_BYOB_CANARY")), ..Default::default() }),
    }, ctx).await.unwrap();

    let (sink, mut inbound_rx) = MockSink::new(None);
    mgr.start(sink.clone());

    let msg = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv()).await.unwrap().unwrap();
    assert_eq!((msg.platform, msg.connection_id.as_str(), msg.text.as_str(), msg.sender_id.as_str()), (ChannelPlatform::Telegram, "tg-byob", "hello from telegram polling", "444555"));

    sink.emit_bot_reply(&ThreadId::new(msg.suggested_thread_id), 12, "reply back to telegram");
    let sent = tokio::time::timeout(TEST_TIMEOUT, sent_rx.recv()).await.unwrap().unwrap();
    assert_eq!(sent["chat_id"], 444555);
    assert!(sent["text"].as_str().unwrap().contains("reply back to telegram"));
    mgr.shutdown().await;
}

#[tokio::test]
async fn managed_bridge_ws_routes_discord_telegram_slack_and_deeplink_bound() {
    let dir = tempfile::tempdir().unwrap();
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<()>();
    let bridge_url = spawn_router(Router::new()
        .route("/v1/host/connect", get(move |ws: WebSocketUpgrade| {
            let dtx = done_tx.clone();
            async move {
                ws.on_upgrade(move |mut s| async move {
                    let frames = [
                        json!({"type":"connected","expiresAt":1_900_000_000u64}),
                        json!({"type":"telegram_deeplink_bound","connectionId":"tg-evil","chatId":"666","nonce":"forged-nonce","telegramUserId":"999"}),
                        json!({"type":"telegram_deeplink_bound","connectionId":"tg-ws-bound","chatId":"777888","nonce":"bridge-nonce-1","chatTitle":"WS Ops","botUsername":"GoatManagedBot","telegramUserId":"777001"}),
                        json!({"type":"inbound_event","event":{"platform":"discord","kind":"interaction","externalScopeId":"G_MANAGED","connectionId":"disc-managed","channelId":"C_DISC_1","interactionId":"int-100","senderId":"U_DISC_1","senderName":"dana","text":"/ask status","dedupKey":"discord:interaction:int-100"}}),
                        json!({"type":"inbound_event","event":{"platform":"telegram","kind":"message","externalScopeId":"777888","connectionId":"tg-ws-bound","channelId":"777888","messageId":"m-tg-1","senderId":"777001","senderName":"tina","text":"hello managed telegram","dedupKey":"telegram:update:9001"}}),
                        json!({"type":"inbound_event","event":{"platform":"slack","kind":"message","externalScopeId":"T1MGD001","connectionId":"slack-T1MGD001","channelId":"C1SLK001","messageId":"1700000001.000100","senderId":"U1SLK001","text":"hello managed slack","dedupKey":"slack:event:Ev0001"}}),
                    ];
                    for f in frames { let _ = s.send(AxumMsg::Text(f.to_string().into())).await; }
                    let _ = dtx.send(());
                    while let Some(Ok(_)) = s.next().await {}
                })
            }
        }))
        .fallback(post(|uri: Uri, Json(b): Json<Value>| async move {
            match uri.path() {
                "/v1/channels/slack/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://slack.com/o","expiresAt":1_900_000_000u64}))),
                "/v1/channels/discord/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://discord.com/o","expiresAt":1_900_000_000u64}))),
                "/v1/channels/telegram/deeplink/start" => (StatusCode::OK, Json(json!({"deepLinkUrl":"https://t.me/GoatManagedBot?start=bridge-nonce-1","nonce":"bridge-nonce-1","expiresAt":1_900_000_000u64}))),
                "/v1/channels/oauth/redeem" if b["handoffCode"] == "slack-mgd" => (StatusCode::OK, Json(json!({"handoff":{"platform":"slack","connectionId":"slack-T1MGD001","teamId":"T1MGD001","teamName":"ManagedSlack","botUserId":"U1BOT999","botToken":"xoxb-MGD-CANARY","expiresIn":3600,"scope":"chat:write"}}))),
                "/v1/channels/oauth/redeem" if b["handoffCode"] == "disc-mgd" => (StatusCode::OK, Json(json!({"handoff":{"platform":"discord","connectionId":"disc-managed","guildId":"G_MANAGED","guildName":"ManagedGuild","botUserId":"D_BOT_9"}}))),
                _ => (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"}))),
            }
        }))).await;

    let (d_api, _) = RecordingDiscordApi::new("ws://127.0.0.1:1");
    let mgr = build_mgr(dir.path(), d_api, None, &bridge_url);
    let ctx = test_ctx();

    let s0 = start_oauth(&mgr, ChannelPlatform::Slack, Some("slack-T1MGD001"), None, None, &ctx).await;
    mgr.handle_op(BotChannelOp::CompleteOAuth { platform: ChannelPlatform::Slack, state: s0, handoff_code: SecretPlaintext::new("slack-mgd") }, ctx.clone()).await.unwrap();
    mgr.handle_op(BotChannelOp::UpdateRouting { platform: ChannelPlatform::Slack, connection_id: "slack-T1MGD001".into(), enabled: Some(true), auth_mode: Some(ChannelAuthMode::Workspace), unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired), channel_scope: Some(ChannelScope::All), allowed_scope_ids: None, bot_bindings: None }, ctx.clone()).await.unwrap();

    let d0 = start_oauth(&mgr, ChannelPlatform::Discord, Some("disc-managed"), None, None, &ctx).await;
    mgr.handle_op(BotChannelOp::CompleteOAuth { platform: ChannelPlatform::Discord, state: d0, handoff_code: SecretPlaintext::new("disc-mgd") }, ctx.clone()).await.unwrap();
    mgr.handle_op(BotChannelOp::UpdateRouting { platform: ChannelPlatform::Discord, connection_id: "disc-managed".into(), enabled: Some(true), auth_mode: Some(ChannelAuthMode::Workspace), unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired), channel_scope: Some(ChannelScope::All), allowed_scope_ids: None, bot_bindings: None }, ctx.clone()).await.unwrap();

    let _ = start_oauth(&mgr, ChannelPlatform::Telegram, Some("tg-ws-bound"), Some("goat"), None, &ctx).await;

    let (sink, mut inbound_rx) = MockSink::new(Some(("jwt-live".into(), "node-live".into())));
    mgr.start(sink);
    tokio::time::timeout(TEST_TIMEOUT, done_rx.recv()).await.unwrap().unwrap();

    let mut seen = Vec::new();
    for _ in 0..3 {
        let m = tokio::time::timeout(TEST_TIMEOUT, inbound_rx.recv()).await.unwrap().unwrap();
        seen.push((m.platform, m.connection_id, m.text));
    }
    assert!(seen.contains(&(ChannelPlatform::Discord, "disc-managed".into(), "/ask status".into())));
    assert!(seen.contains(&(ChannelPlatform::Telegram, "tg-ws-bound".into(), "hello managed telegram".into())));
    assert!(seen.contains(&(ChannelPlatform::Slack, "slack-T1MGD001".into(), "hello managed slack".into())));

    assert!(mgr.telegram().get_connection("tg-evil").unwrap().is_none());
    let (tg_cfg, tg_links) = mgr.telegram().get_connection("tg-ws-bound").unwrap().expect("correlated deeplink bound");
    assert_eq!((tg_cfg.external_scope_id.as_deref(), tg_links.len(), tg_links[0].external_user_id.as_str()), (Some("777888"), 1, "777001"));
    mgr.shutdown().await;
}
