//! Unified multi-platform bot channel orchestration (Slack multi-workspace OAuth v2 + Socket Mode
//! BYOB, Discord Managed OAuth2 + BYOB, Telegram 1-Click Deep-Link + BYOB).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use goat2_contracts::{
    BotChannelOp, BotChannelResult, BotId, ChannelConnectionConfig, ChannelConnectionMode,
    ChannelConnectionStatus, ChannelLinkCodeView, ChannelLinkedUserView, ChannelPingView,
    ChannelPlatform, ChannelScopeOption, SlackConnectionConfig,
};
use goat2_host_kit::http_guard::CHANNEL_OAUTH_CALLBACK_PATH;
use goat2_host_kit::push::{credentials as push_creds, sign::PushSigner, sign::node_id};
use tokio::sync::watch;

use crate::bridge_client::{
    BridgeClientConfig, BridgeError, BridgeHttpClient, DEFAULT_CHANNELS_BRIDGE_URL,
    PendingChannelOAuth, PendingChannelOAuthStore, RedeemedOAuthGrant,
};
use crate::discord::{
    DiscordBridgeUnbinder, DiscordChannelManager, DiscordCompleteOAuthRequest,
    DiscordConfigureByobRequest, DiscordManagerError, DiscordRestClient,
    DiscordUpdateRoutingRequest, InMemoryDiscordLeaseBackend,
};
use crate::slack::lease::InMemoryControlLeaseBackend;
use crate::slack::{
    SLACK_OWNER_ACCOUNT_ID, SlackChannelManager, SlackConfigureRequest, SlackCredentialsUpdate,
    SlackManagerError, map_slack_status, slack_to_unified_config, to_slack_auth_mode,
    to_slack_bindings, to_slack_scope,
};
use crate::slack_bridge::rfc3339;
use crate::slack_oauth::{
    DEFAULT_SLACK_CONNECTION_ID, SlackOAuthTokenBundle, SlackOAuthTokenStore,
};
use crate::telegram::{
    TelegramChannelManager, TelegramCompleteDeeplinkRequest, TelegramConfigureByobRequest,
    TelegramManagerError, TelegramUpdateRoutingRequest,
};

const SLACK_LINK_CODE_TTL_MS: u64 = 15 * 60 * 1000;

#[derive(Debug, thiserror::Error)]
pub enum UnifiedChannelError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    NotAllowed(String),
    #[error("{0}")]
    NotAvailable(String),
    #[error("OAuth session expired or invalid")]
    InvalidState,
    #[error("{0}")]
    Upstream(String),
    #[error("{0}")]
    Internal(String),
}

#[async_trait]
pub trait SlackRuntimeBridge: Send + Sync {
    async fn start_bridge(&self, connection_id: &str, reconnect: bool) -> Result<(), String>;
    async fn stop_bridge(&self, connection_id: &str, reason: &str);
    async fn list_channels(&self, connection_id: &str) -> Result<Vec<ChannelScopeOption>, UnifiedChannelError>;
}

#[derive(Default, Clone)]
pub struct ChannelOpContext {
    pub entitlement_jwt: Option<String>,
    pub node_id: Option<String>,
    pub local_host_base_url: Option<String>,
    pub holder_machine_id: Option<String>,
    pub slack_bridge: Option<Arc<dyn SlackRuntimeBridge>>,
}

pub struct UnifiedBotChannelsManager {
    slack: Arc<SlackChannelManager>,
    slack_oauth: Arc<SlackOAuthTokenStore>,
    discord: Arc<DiscordChannelManager>,
    telegram: Arc<TelegramChannelManager>,
    pending_oauth: Arc<PendingChannelOAuthStore>,
    bridge_http: BridgeHttpClient,
    data_dir: PathBuf,
    holder_id: String,
    shutdown_tx: watch::Sender<bool>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl UnifiedBotChannelsManager {
    pub fn open(data_dir: PathBuf, slack: Arc<SlackChannelManager>) -> Result<Self, UnifiedChannelError> {
        let ie = |t: &str, e: &dyn std::fmt::Display| UnifiedChannelError::Internal(format!("{t}: {e}"));
        let slack_oauth = Arc::new(SlackOAuthTokenStore::open(data_dir.join("channels/slack/secrets")).map_err(|e| ie("slack oauth", &e))?);
        let d_api = Arc::new(DiscordRestClient::new().map_err(|e| ie("discord rest", &e))?);
        let discord = Arc::new(DiscordChannelManager::open_at(&data_dir, data_dir.join("channels/discord/secrets"), d_api, Arc::new(InMemoryDiscordLeaseBackend::new())).map_err(|e| ie("discord", &e))?);
        let tg = data_dir.join("channels/telegram");
        let telegram = Arc::new(TelegramChannelManager::open_at(&tg, tg.join("secrets"), Arc::new(InMemoryControlLeaseBackend::new())).map_err(|e| ie("telegram", &e))?);
        let cfg = BridgeClientConfig::from_env().unwrap_or_else(|_| BridgeClientConfig {
            http_base_url: DEFAULT_CHANNELS_BRIDGE_URL.to_owned(),
            ws_url: "wss://channels.trygoat.ai/v1/host/connect".to_owned(),
        });
        let bridge_http = BridgeHttpClient::new(cfg).map_err(|e| ie("bridge", &e))?;
        Ok(Self::with_parts(slack, slack_oauth, discord, telegram, Arc::new(PendingChannelOAuthStore::default()), bridge_http, data_dir))
    }

    #[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason dependency-injection constructor
    pub fn with_parts(
        slack: Arc<SlackChannelManager>, slack_oauth: Arc<SlackOAuthTokenStore>,
        discord: Arc<DiscordChannelManager>, telegram: Arc<TelegramChannelManager>,
        pending_oauth: Arc<PendingChannelOAuthStore>, bridge_http: BridgeHttpClient, data_dir: PathBuf,
    ) -> Self {
        let (shutdown_tx, _) = watch::channel(false);
        Self {
            slack, slack_oauth, discord, telegram, pending_oauth, bridge_http, data_dir,
            holder_id: format!("host-{}", uuid::Uuid::new_v4()), shutdown_tx, tasks: Mutex::new(Vec::new()),
        }
    }

    pub fn slack(&self) -> &Arc<SlackChannelManager> { &self.slack }
    pub fn slack_oauth(&self) -> &Arc<SlackOAuthTokenStore> { &self.slack_oauth }
    pub fn discord(&self) -> &Arc<DiscordChannelManager> { &self.discord }
    pub fn telegram(&self) -> &Arc<TelegramChannelManager> { &self.telegram }
    pub fn pending_oauth(&self) -> &Arc<PendingChannelOAuthStore> { &self.pending_oauth }
    pub fn start(&self) { let _ = self.shutdown_tx.send(false); }

    pub async fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        let hs: Vec<_> = self.tasks.lock().unwrap_or_else(|p| p.into_inner()).drain(..).collect();
        for h in &hs { h.abort(); }
        for h in hs { let _ = h.await; }
    }

    pub async fn handle_op(&self, op: BotChannelOp, ctx: ChannelOpContext) -> Result<BotChannelResult, UnifiedChannelError> {
        use BotChannelOp::*;
        match op {
            ListConnections { platform } => self.list_connections(platform),
            GetConnection { platform, connection_id } => self.get_connection(platform, &connection_id),
            StartOAuth { platform, connection_id, target_bot_id, callback_origin, .. } => {
                self.start_oauth(platform, connection_id, target_bot_id, callback_origin, &ctx).await
            }
            CompleteOAuth { platform, state, handoff_code } => {
                self.complete_oauth(platform, &state, handoff_code.as_str(), &ctx).await
            }
            ConfigureByob { .. } => self.configure_byob(op, &ctx).await,
            UpdateRouting { .. } => self.update_routing(op, &ctx).await,
            TestPing { platform, connection_id } => self.test_ping(platform, &connection_id).await,
            Reconnect { platform, connection_id } => self.reconnect(platform, &connection_id, &ctx).await,
            Disconnect { platform, connection_id } => self.disconnect(platform, &connection_id, &ctx).await,
            RemoveConnection { platform, connection_id } => self.remove_connection(platform, &connection_id, &ctx).await,
            IssueLinkCode { platform, connection_id } => self.issue_link_code(platform, &connection_id),
            UnlinkUser { platform, connection_id, external_user_id } => {
                self.unlink_user(platform, &connection_id, &external_user_id)
            }
            ListScopes { platform, connection_id } => self.list_scopes(platform, &connection_id, &ctx).await,
        }
    }

    pub async fn complete_loopback_callback(
        &self,
        state: Option<&str>,
        handoff_code: Option<&str>,
        platform_hint: Option<&str>,
        ctx: ChannelOpContext,
    ) -> Result<String, UnifiedChannelError> {
        let state = non_empty(state).ok_or_else(|| UnifiedChannelError::InvalidRequest("Missing OAuth state".into()))?;
        let handoff = non_empty(handoff_code).ok_or_else(|| UnifiedChannelError::InvalidRequest("Missing OAuth handoff code".into()))?;
        let pending = match platform_hint.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("slack") => self.pending_oauth.take(state, ChannelPlatform::Slack).map_err(map_bridge_err)?,
            Some("discord") => self.pending_oauth.take(state, ChannelPlatform::Discord).map_err(map_bridge_err)?,
            Some("telegram") => self.pending_oauth.take(state, ChannelPlatform::Telegram).map_err(map_bridge_err)?,
            Some(_) => return Err(UnifiedChannelError::InvalidRequest("Unsupported platform".into())),
            None => self.take_any_platform(state)?,
        };
        let (cfg, _) = self.complete_pending_oauth(pending, handoff, &ctx).await?;
        Ok(format_callback_label(&cfg))
    }

    pub fn complete_telegram_deeplink_bound(
        &self,
        connection_id: Option<String>,
        chat_id: String,
        chat_title: Option<String>,
        bot_id: Option<String>,
        bot_username: Option<String>,
        target_bot_id: Option<BotId>,
    ) -> Result<ChannelConnectionConfig, UnifiedChannelError> {
        self.telegram.complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
            connection_id, chat_id, chat_title, bot_id, bot_username, target_bot_id,
            linked_external_user_id: None, linked_goat_account_id: None, now_ms: now_ms(),
        }).map_err(map_telegram_err)
    }

    fn take_any_platform(&self, state: &str) -> Result<PendingChannelOAuth, UnifiedChannelError> {
        for plat in [ChannelPlatform::Slack, ChannelPlatform::Discord, ChannelPlatform::Telegram] {
            match self.pending_oauth.take(state, plat) {
                Ok(p) => return Ok(p),
                Err(BridgeError::OAuthPlatformMismatch) => continue,
                Err(e) => return Err(map_bridge_err(e)),
            }
        }
        Err(UnifiedChannelError::InvalidState)
    }

    fn list_connections(&self, plat: Option<ChannelPlatform>) -> Result<BotChannelResult, UnifiedChannelError> {
        let mut connections = Vec::new();
        if plat.is_none() || plat == Some(ChannelPlatform::Slack) {
            let rows = self.slack.list_connections(now_ms()).map_err(|e| map_slack_err(&self.slack, "", e))?;
            connections.extend(rows.into_iter().map(|c| self.slack_to_unified(c)));
        }
        if plat.is_none() || plat == Some(ChannelPlatform::Discord) {
            connections.extend(self.discord.list_connections().map_err(map_discord_err)?);
        }
        if plat.is_none() || plat == Some(ChannelPlatform::Telegram) {
            connections.extend(self.telegram.list_connections().map_err(map_telegram_err)?);
        }
        Ok(BotChannelResult::Connections { connections })
    }

    fn get_connection(&self, plat: ChannelPlatform, cid: &str) -> Result<BotChannelResult, UnifiedChannelError> {
        let nf = || UnifiedChannelError::NotFound(cid.to_owned());
        let (connection, linked_users) = match plat {
            ChannelPlatform::Slack => self.slack_connection_with_links(cid)?,
            ChannelPlatform::Discord => self.discord.get_connection(cid).map_err(map_discord_err)?.ok_or_else(nf)?,
            ChannelPlatform::Telegram => self.telegram.get_connection(cid).map_err(map_telegram_err)?.ok_or_else(nf)?,
        };
        Ok(BotChannelResult::Connection { connection, linked_users })
    }

    async fn start_oauth(
        &self,
        plat: ChannelPlatform,
        connection_id: Option<String>,
        target_bot_id: Option<BotId>,
        callback_origin: Option<String>,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let req_id = non_empty(connection_id.as_deref()).unwrap_or("");
        let cb = resolve_callback_target(callback_origin.as_deref(), ctx.local_host_base_url.as_deref())?;
        let (jwt, nid) = self.require_bridge_auth(ctx)?;
        let pkce = matches!(plat, ChannelPlatform::Slack | ChannelPlatform::Discord);
        let p = self.pending_oauth.issue(plat, req_id, target_bot_id.clone(), &cb, pkce).map_err(map_bridge_err)?;
        let hint = if !req_id.is_empty() { req_id } else { default_oauth_hint(plat) };
        let oauth_start = match plat {
            ChannelPlatform::Slack | ChannelPlatform::Discord => self
                .bridge_http.init_oauth(&jwt, &nid, plat, hint, &p.state, &cb, p.code_challenge.as_deref())
                .await.map_err(map_bridge_err)?,
            ChannelPlatform::Telegram => {
                let mut r = self.bridge_http
                    .start_telegram_deeplink(&jwt, &nid, hint, target_bot_id.as_ref().map(|b| b.as_str()))
                    .await.map_err(map_bridge_err)?;
                r.state = p.state;
                r
            }
        };
        Ok(BotChannelResult::OAuthStart { oauth_start })
    }

    async fn complete_oauth(&self, plat: ChannelPlatform, state: &str, handoff: &str, ctx: &ChannelOpContext) -> Result<BotChannelResult, UnifiedChannelError> {
        let (Some(s), Some(h)) = (non_empty(Some(state)), non_empty(Some(handoff))) else {
            return Err(UnifiedChannelError::InvalidRequest("state and handoffCode required".into()));
        };
        let pending = self.pending_oauth.take(s, plat).map_err(map_bridge_err)?;
        let (connection, linked_users) = self.complete_pending_oauth(pending, h, ctx).await?;
        Ok(BotChannelResult::Connection { connection, linked_users })
    }

    async fn complete_pending_oauth(
        &self,
        p: PendingChannelOAuth,
        handoff: &str,
        ctx: &ChannelOpContext,
    ) -> Result<(ChannelConnectionConfig, Vec<ChannelLinkedUserView>), UnifiedChannelError> {
        match p.platform {
            ChannelPlatform::Slack => {
                let (jwt, nid) = self.require_bridge_auth(ctx)?;
                let RedeemedOAuthGrant::Slack {
                    connection_id, team_id, team_name, bot_user_id, bot_token, refresh_token, expires_at_ms, scopes, ..
                } = self.bridge_http.redeem_oauth(&jwt, &nid, ChannelPlatform::Slack, handoff, &p.state, p.code_verifier.as_deref()).await.map_err(map_bridge_err)? else {
                    return Err(UnifiedChannelError::Upstream("unexpected grant type".into()));
                };
                let cid = choose_oauth_conn_id(&p.connection_id, &connection_id, "slack-oauth", &format!("slack-{team_id}"));
                let bundle = SlackOAuthTokenBundle {
                    connection_id: cid.clone(), bot_token, refresh_token, expires_at_ms,
                    team_id: team_id.clone(), team_name, bot_user_id: bot_user_id.clone(), scopes,
                };
                self.slack_oauth.save(&bundle).map_err(|e| UnifiedChannelError::Internal(format!("seal slack oauth: {e}")))?;
                let (slack, id, target) = (self.slack.clone(), cid.clone(), p.target_bot_id);
                tokio::task::spawn_blocking(move || slack.upsert_oauth_connection(&id, &team_id, bot_user_id.as_deref(), target, now_ms()))
                    .await.map_err(|_| UnifiedChannelError::Internal("slack oauth task failed".into()))?
                    .map_err(|e| map_slack_err(&self.slack, &cid, e))?;
                self.slack_connection_with_links(&cid)
            }
            ChannelPlatform::Discord => {
                let (jwt, nid) = self.require_bridge_auth(ctx)?;
                let RedeemedOAuthGrant::Discord { connection_id, guild_id, guild_name, bot_user_id, .. } =
                    self.bridge_http.redeem_oauth(&jwt, &nid, ChannelPlatform::Discord, handoff, &p.state, p.code_verifier.as_deref()).await.map_err(map_bridge_err)? else {
                    return Err(UnifiedChannelError::Upstream("unexpected grant type".into()));
                };
                let cid = choose_oauth_conn_id(&p.connection_id, &connection_id, "discord-oauth", &format!("discord-{guild_id}"));
                self.discord.complete_oauth_managed(DiscordCompleteOAuthRequest {
                    connection_id: cid.clone(), guild_id, guild_name, bot_user_id, bot_handle: None, target_bot_id: p.target_bot_id,
                }).map_err(map_discord_err)?;
                self.discord.get_connection(&cid).map_err(map_discord_err)?.ok_or_else(|| UnifiedChannelError::NotFound(cid))
            }
            ChannelPlatform::Telegram => {
                let (chat_id, chat_title, bot_id, bot_username, ext_uid) = parse_telegram_handoff(handoff);
                let cid = if !p.connection_id.is_empty() { p.connection_id } else { format!("telegram-{chat_id}") };
                let cfg = self.telegram.complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
                    connection_id: Some(cid), chat_id, chat_title, bot_id, bot_username, target_bot_id: p.target_bot_id,
                    linked_external_user_id: ext_uid, linked_goat_account_id: Some(SLACK_OWNER_ACCOUNT_ID.to_owned()), now_ms: now_ms(),
                }).map_err(map_telegram_err)?;
                self.telegram.get_connection(&cfg.connection_id).map_err(map_telegram_err)?.ok_or_else(|| UnifiedChannelError::NotFound(cfg.connection_id))
            }
        }
    }

    async fn configure_byob(&self, op: BotChannelOp, ctx: &ChannelOpContext) -> Result<BotChannelResult, UnifiedChannelError> {
        let BotChannelOp::ConfigureByob {
            platform, connection_id, enabled, auth_mode, unlinked_runtime_mode_ceiling,
            channel_scope, allowed_scope_ids, bot_bindings, credentials,
        } = op else {
            return Err(UnifiedChannelError::Internal("expected ConfigureByob".into()));
        };
        let cid = match platform {
            ChannelPlatform::Slack => {
                let cid = non_empty(connection_id.as_deref()).map(str::to_owned).unwrap_or_else(|| {
                    if self.slack.list_connection_ids().is_empty() { DEFAULT_SLACK_CONNECTION_ID.to_owned() }
                    else { format!("slack-{}", short_id()) }
                });
                if let Some(b) = &ctx.slack_bridge { b.stop_bridge(&cid, "settings changed").await; }
                let req = SlackConfigureRequest {
                    connection_id: cid.clone(), enabled,
                    credentials: credentials.map(|c| SlackCredentialsUpdate {
                        app_token: c.app_token.map(|s| s.as_str().to_owned()),
                        bot_token: c.bot_token.map(|s| s.as_str().to_owned()),
                        signing_secret: c.signing_secret.map(|s| s.as_str().to_owned()),
                        user_token: c.user_token.map(|s| s.as_str().to_owned()),
                        clear_user_token: false, clear_credentials: c.clear_credentials,
                    }),
                    auth_mode: auth_mode.map(to_slack_auth_mode),
                    unlinked_runtime_mode_ceiling,
                    channel_scope: channel_scope.map(to_slack_scope),
                    allowed_channel_ids: allowed_scope_ids,
                    bot_bindings: bot_bindings.map(to_slack_bindings),
                    ..SlackConfigureRequest::default()
                };
                let (slack, id) = (self.slack.clone(), cid.clone());
                tokio::task::spawn_blocking(move || slack.configure_connection(req, now_ms()))
                    .await
                    .map_err(|_| UnifiedChannelError::Internal("slack configure failed".into()))?
                    .map_err(|e| map_slack_err(&self.slack, &id, e))?;
                if enabled {
                    if let Some(b) = &ctx.slack_bridge { let _ = b.start_bridge(&cid, false).await; }
                } else {
                    let _ = self.slack.stop_connection(&cid, &self.holder(ctx), now_ms());
                }
                cid
            }
            ChannelPlatform::Discord => {
                let cid = non_empty(connection_id.as_deref()).map(str::to_owned)
                    .unwrap_or_else(|| format!("discord-{}", short_id()));
                let (bot_token, public_key, clear_credentials) = credentials.map_or((None, None, false), |c| {
                    (c.bot_token.map(|s| s.as_str().to_owned()), c.public_key.map(|s| s.as_str().to_owned()), c.clear_credentials)
                });
                self.discord.configure_byob(DiscordConfigureByobRequest {
                    connection_id: cid, enabled, bot_token, public_key, clear_credentials,
                    guild_id: None, guild_name: None, auth_mode, unlinked_runtime_mode_ceiling,
                    channel_scope, allowed_scope_ids, bot_bindings,
                }).await.map_err(map_discord_err)?.connection_id
            }
            ChannelPlatform::Telegram => self.telegram.configure_byob(TelegramConfigureByobRequest {
                connection_id, enabled, auth_mode, unlinked_runtime_mode_ceiling,
                channel_scope, allowed_scope_ids, bot_bindings, credentials,
            }).await.map_err(map_telegram_err)?.connection_id,
        };
        self.get_connection(platform, &cid)
    }

    async fn update_routing(&self, op: BotChannelOp, ctx: &ChannelOpContext) -> Result<BotChannelResult, UnifiedChannelError> {
        let BotChannelOp::UpdateRouting {
            platform, connection_id, enabled, auth_mode, unlinked_runtime_mode_ceiling,
            channel_scope, allowed_scope_ids, bot_bindings,
        } = op else {
            return Err(UnifiedChannelError::Internal("expected UpdateRouting".into()));
        };
        match platform {
            ChannelPlatform::Slack => {
                let upd = self.slack.update_routing(
                    &connection_id, enabled, auth_mode.map(to_slack_auth_mode), unlinked_runtime_mode_ceiling,
                    channel_scope.map(to_slack_scope), allowed_scope_ids, bot_bindings.map(to_slack_bindings), now_ms(),
                ).map_err(|e| map_slack_err(&self.slack, &connection_id, e))?;
                if enabled == Some(false) {
                    if let Some(b) = &ctx.slack_bridge { b.stop_bridge(&connection_id, "disabled").await; }
                    let _ = self.slack.stop_connection(&connection_id, &self.holder(ctx), now_ms());
                } else if enabled == Some(true) && upd.has_app_token && let Some(b) = &ctx.slack_bridge {
                    let _ = b.start_bridge(&connection_id, false).await;
                }
            }
            ChannelPlatform::Discord => {
                self.discord.update_routing(DiscordUpdateRoutingRequest {
                    connection_id: connection_id.clone(), enabled, auth_mode,
                    unlinked_runtime_mode_ceiling, channel_scope, allowed_scope_ids, bot_bindings,
                }).map_err(map_discord_err)?;
            }
            ChannelPlatform::Telegram => {
                self.telegram.update_routing(TelegramUpdateRoutingRequest {
                    connection_id: connection_id.clone(), enabled, auth_mode,
                    unlinked_runtime_mode_ceiling, channel_scope, allowed_scope_ids, bot_bindings,
                }).map_err(map_telegram_err)?;
            }
        }
        self.get_connection(platform, &connection_id)
    }

    async fn test_ping(&self, plat: ChannelPlatform, cid: &str) -> Result<BotChannelResult, UnifiedChannelError> {
        let (ping, connection) = match plat {
            ChannelPlatform::Slack => self.ping_slack(cid).await?,
            ChannelPlatform::Discord => self.discord.test_ping(cid).await.map_err(map_discord_err)?,
            ChannelPlatform::Telegram => self.telegram.test_ping(cid).await.map_err(map_telegram_err)?,
        };
        Ok(BotChannelResult::Ping { ping, connection: Some(connection) })
    }

    async fn ping_slack(&self, cid: &str) -> Result<(ChannelPingView, ChannelConnectionConfig), UnifiedChannelError> {
        let started = Instant::now();
        let cfg = self.slack.get_connection(cid, now_ms())
            .map_err(|e| map_slack_err(&self.slack, cid, e))?
            .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
        if self.slack_oauth.load(cid).ok().flatten().is_some() && !cfg.has_app_token {
            let u = self.slack_to_unified(cfg);
            let ready = u.enabled && u.has_bot_token;
            let status = if ready { ChannelConnectionStatus::Connected } else { ChannelConnectionStatus::Disabled };
            let msg = if ready { "Managed Slack OAuth connection ready" } else { "Managed Slack connection is disabled" };
            return Ok((make_ping(&u, ready, ready, status, msg.into(), started), u));
        }
        let (slack, id) = (self.slack.clone(), cid.to_owned());
        let report = tokio::task::spawn_blocking(move || slack.test_ping(&id, now_ms()))
            .await
            .map_err(|_| UnifiedChannelError::Internal("slack ping task failed".into()))?;
        let u = self.slack.get_connection(cid, now_ms())
            .map_err(|e| map_slack_err(&self.slack, cid, e))?
            .map(|c| self.slack_to_unified(c))
            .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
        let (ok, ready, status, msg) = match report {
            Ok(r) => (r.ready, r.ready, map_slack_status(r.status), r.message),
            Err(e) => (false, false, ChannelConnectionStatus::Error, self.slack.redact_error(cid, &e.to_string())),
        };
        Ok((make_ping(&u, ok, ready, status, msg, started), u))
    }

    async fn reconnect(&self, plat: ChannelPlatform, cid: &str, ctx: &ChannelOpContext) -> Result<BotChannelResult, UnifiedChannelError> {
        let holder = self.holder(ctx);
        match plat {
            ChannelPlatform::Slack => {
                let cfg = self.slack.get_connection(cid, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?
                    .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
                if self.slack_oauth.load(cid).ok().flatten().is_some() && !cfg.has_app_token {
                    self.slack.update_routing(cid, Some(true), None, None, None, None, None, now_ms())
                        .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                } else if let Some(b) = &ctx.slack_bridge {
                    b.start_bridge(cid, true).await.map_err(UnifiedChannelError::NotAvailable)?;
                } else {
                    self.slack.reconnect_connection(cid, &holder, now_ms())
                        .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                }
            }
            ChannelPlatform::Discord => { self.discord.reconnect(cid, &holder, now_ms()).map_err(map_discord_err)?; }
            ChannelPlatform::Telegram => { self.telegram.reconnect(cid, &holder, now_ms()).map_err(map_telegram_err)?; }
        }
        self.get_connection(plat, cid)
    }

    async fn disconnect(&self, plat: ChannelPlatform, cid: &str, ctx: &ChannelOpContext) -> Result<BotChannelResult, UnifiedChannelError> {
        let holder = self.holder(ctx);
        match plat {
            ChannelPlatform::Slack => {
                if let Some(b) = &ctx.slack_bridge { b.stop_bridge(cid, "disconnected").await; }
                self.slack.update_routing(cid, Some(false), None, None, None, None, None, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                let _ = self.slack.stop_connection(cid, &holder, now_ms());
            }
            ChannelPlatform::Discord => { self.discord.disconnect(cid, &holder, None, now_ms()).map_err(map_discord_err)?; }
            ChannelPlatform::Telegram => { self.telegram.disconnect(cid, Some(&holder), None, now_ms()).map_err(map_telegram_err)?; }
        }
        self.get_connection(plat, cid)
    }

    async fn remove_connection(&self, plat: ChannelPlatform, cid: &str, ctx: &ChannelOpContext) -> Result<BotChannelResult, UnifiedChannelError> {
        let holder = self.holder(ctx);
        match plat {
            ChannelPlatform::Slack => {
                let oauth = self.slack_oauth.load(cid).ok().flatten();
                if let Some(b) = &ctx.slack_bridge { b.stop_bridge(cid, "connection removed").await; }
                let team = self.slack.remove_connection(cid, &holder, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                let _ = self.slack_oauth.remove(cid);
                let scope = team.or_else(|| oauth.as_ref().map(|b| b.team_id.clone()));
                let warn = match (oauth.is_some(), scope.as_deref()) {
                    (true, Some(s)) => self.try_unbind_scope(ctx, ChannelPlatform::Slack, s).await,
                    _ => None,
                };
                Ok(BotChannelResult::Removed { connection_id: cid.to_owned(), remote_revoke_warning: warn })
            }
            ChannelPlatform::Discord => {
                let managed = self.discord.get_connection(cid).map_err(map_discord_err)?
                    .is_some_and(|(c, _)| c.mode == ChannelConnectionMode::OAuthManaged);
                let unbinder = BridgeUnbindAdapter { bridge_http: self.bridge_http.clone(), auth: self.resolve_bridge_auth(ctx), managed };
                let rem = self.discord.remove_connection_with_unbinder(cid, Some(&unbinder)).await.map_err(map_discord_err)?;
                Ok(BotChannelResult::Removed { connection_id: rem.connection_id, remote_revoke_warning: rem.remote_revoke_warning })
            }
            ChannelPlatform::Telegram => {
                let managed = self.telegram.get_connection(cid).map_err(map_telegram_err)?
                    .is_some_and(|(c, _)| c.mode == ChannelConnectionMode::OAuthManaged);
                let (bridge, auth) = (self.bridge_http.clone(), self.resolve_bridge_auth(ctx));
                let rem = self.telegram.remove_connection(cid, Some(&holder), None, now_ms(), |_, chat_id| {
                    let scope = chat_id.map(str::to_owned);
                    async move {
                        if !managed { return Ok(()); }
                        let Some(scope) = scope else { return Ok(()); };
                        let Some((jwt, nid)) = auth else {
                            return Err("host entitlement unavailable for remote unbind".into());
                        };
                        bridge.unbind_scope(&jwt, &nid, ChannelPlatform::Telegram, &scope).await.map_err(|e| e.to_string())
                    }
                }).await.map_err(map_telegram_err)?;
                Ok(BotChannelResult::Removed { connection_id: rem.connection_id, remote_revoke_warning: rem.remote_revoke_warning })
            }
        }
    }

    fn issue_link_code(&self, plat: ChannelPlatform, cid: &str) -> Result<BotChannelResult, UnifiedChannelError> {
        let now = now_ms();
        let link_code = match plat {
            ChannelPlatform::Slack => {
                let i = self.slack.issue_link_code(cid, SLACK_OWNER_ACCOUNT_ID, now, SLACK_LINK_CODE_TTL_MS)
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                ChannelLinkCodeView { code: i.code, expires_at: rfc3339(i.expires_at_ms), deep_link_url: None }
            }
            ChannelPlatform::Discord => self.discord.issue_link_code(cid, SLACK_OWNER_ACCOUNT_ID, now).map_err(map_discord_err)?,
            ChannelPlatform::Telegram => self.telegram.issue_link_code(cid, SLACK_OWNER_ACCOUNT_ID, now).map_err(map_telegram_err)?,
        };
        Ok(BotChannelResult::LinkCode { link_code })
    }

    fn unlink_user(&self, plat: ChannelPlatform, cid: &str, uid: &str) -> Result<BotChannelResult, UnifiedChannelError> {
        match plat {
            ChannelPlatform::Slack => {
                let team = self.slack.get_connection(cid, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?
                    .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?
                    .team_id.unwrap_or_default();
                self.slack.unlink_user(cid, &team, uid).map_err(|e| map_slack_err(&self.slack, cid, e))?;
            }
            ChannelPlatform::Discord => { self.discord.unlink_user(cid, uid).map_err(map_discord_err)?; }
            ChannelPlatform::Telegram => { self.telegram.unlink_user(cid, uid).map_err(map_telegram_err)?; }
        }
        self.get_connection(plat, cid)
    }

    async fn list_scopes(&self, plat: ChannelPlatform, cid: &str, ctx: &ChannelOpContext) -> Result<BotChannelResult, UnifiedChannelError> {
        let scopes = match plat {
            ChannelPlatform::Slack => if let Some(b) = &ctx.slack_bridge {
                b.list_channels(cid).await?
            } else {
                let cfg = self.slack.get_connection(cid, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?
                    .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
                cfg.allowed_channel_ids.into_iter().map(|id| ChannelScopeOption {
                    name: id.clone(), id, is_private: false, is_member: true, kind: Some("channel".into()),
                }).collect()
            },
            ChannelPlatform::Discord => self.discord.list_scopes(cid).await.map_err(map_discord_err)?,
            ChannelPlatform::Telegram => self.telegram.list_scopes(cid).map_err(map_telegram_err)?,
        };
        Ok(BotChannelResult::Scopes { scopes })
    }

    fn slack_connection_with_links(&self, cid: &str) -> Result<(ChannelConnectionConfig, Vec<ChannelLinkedUserView>), UnifiedChannelError> {
        let cfg = self.slack.get_connection(cid, now_ms())
            .map_err(|e| map_slack_err(&self.slack, cid, e))?
            .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
        let links = self.slack.list_linked_users(cid)
            .map_err(|e| map_slack_err(&self.slack, cid, e))?
            .into_iter()
            .map(|u| ChannelLinkedUserView {
                external_user_id: u.slack_user_id, external_scope_id: Some(u.team_id),
                goat_account_id: u.goat_account_id, linked_at: rfc3339(u.linked_at_ms), display_name: None,
            })
            .collect();
        Ok((self.slack_to_unified(cfg), links))
    }

    fn slack_to_unified(&self, cfg: SlackConnectionConfig) -> ChannelConnectionConfig {
        let oauth = self.slack_oauth.load(&cfg.connection_id).ok().flatten();
        slack_to_unified_config(cfg, oauth.as_ref())
    }

    async fn try_unbind_scope(&self, ctx: &ChannelOpContext, plat: ChannelPlatform, scope: &str) -> Option<String> {
        let Some((jwt, nid)) = self.resolve_bridge_auth(ctx) else {
            return Some("Local connection removed, but host entitlement was unavailable to unbind remote bridge.".into());
        };
        self.bridge_http.unbind_scope(&jwt, &nid, plat, scope).await.err()
            .map(|e| goat2_secret_redaction::redact_text(&e.to_string()))
    }

    fn resolve_bridge_auth(&self, ctx: &ChannelOpContext) -> Option<(String, String)> {
        if let (Some(jwt), Some(nid)) = (non_empty(ctx.entitlement_jwt.as_deref()), non_empty(ctx.node_id.as_deref())) {
            return Some((jwt.to_owned(), nid.to_owned()));
        }
        let creds = push_creds::load(&self.data_dir.join("pen"), None).ok()?;
        Some((creds.token, node_id(&creds.signer.public_key())))
    }

    fn require_bridge_auth(&self, ctx: &ChannelOpContext) -> Result<(String, String), UnifiedChannelError> {
        self.resolve_bridge_auth(ctx).ok_or_else(|| {
            UnifiedChannelError::NotAllowed("Sign in to your GOAT account for 1-Click channel onboarding, or use BYOB mode.".into())
        })
    }

    fn holder(&self, ctx: &ChannelOpContext) -> String {
        non_empty(ctx.holder_machine_id.as_deref()).map(str::to_owned).unwrap_or_else(|| self.holder_id.clone())
    }
}

struct BridgeUnbindAdapter { bridge_http: BridgeHttpClient, auth: Option<(String, String)>, managed: bool }

#[async_trait]
impl DiscordBridgeUnbinder for BridgeUnbindAdapter {
    async fn unbind_guild(&self, _: &str, guild_id: &str) -> Result<(), String> {
        if !self.managed { return Ok(()); }
        let Some((jwt, nid)) = self.auth.as_ref() else {
            return Err("host entitlement unavailable for remote unbind".into());
        };
        self.bridge_http.unbind_scope(jwt, nid, ChannelPlatform::Discord, guild_id).await.map_err(|e| e.to_string())
    }
}

fn make_ping(
    u: &ChannelConnectionConfig, ok: bool, ready: bool, status: ChannelConnectionStatus, message: String, started: Instant,
) -> ChannelPingView {
    ChannelPingView {
        ok, ready, status, message,
        external_scope_id: u.external_scope_id.clone(), display_name: u.display_name.clone(),
        bot_handle: u.bot_handle.clone(), latency_ms: Some(started.elapsed().as_millis() as u64),
    }
}

fn parse_telegram_handoff(raw: &str) -> (String, Option<String>, Option<String>, Option<String>, Option<String>) {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw)
        && let Some(cid) = v.get("chatId").and_then(|c| c.as_str().map(str::to_owned).or_else(|| c.as_i64().map(|n| n.to_string())))
    {
        let s = |k| v.get(k).and_then(serde_json::Value::as_str).map(str::to_owned);
        return (cid, s("chatTitle"), s("botId"), s("botUsername"), s("externalUserId"));
    }
    (raw.to_owned(), None, None, None, None)
}

fn resolve_callback_target(cb: Option<&str>, base: Option<&str>) -> Result<String, UnifiedChannelError> {
    let Some(origin) = non_empty(cb).or_else(|| non_empty(base)) else { return Ok("manual".into()); };
    if origin == "manual" { return Ok("manual".into()); }
    let ok = origin.starts_with("http://127.0.0.1") || origin.starts_with("http://localhost")
        || origin.starts_with("http://[::1]") || origin.starts_with("goat://");
    if !ok { return Err(UnifiedChannelError::InvalidRequest("callback_origin must be loopback, goat://, or manual".into())); }
    Ok(if origin.ends_with(CHANNEL_OAUTH_CALLBACK_PATH) { origin.to_owned() } else { format!("{}{CHANNEL_OAUTH_CALLBACK_PATH}", origin.trim_end_matches('/')) })
}

fn default_oauth_hint(p: ChannelPlatform) -> &'static str {
    match p { ChannelPlatform::Slack => "slack-oauth", ChannelPlatform::Discord => "discord-oauth", ChannelPlatform::Telegram => "telegram-managed" }
}
fn format_callback_label(c: &ChannelConnectionConfig) -> String {
    let p = match c.platform { ChannelPlatform::Slack => "Slack", ChannelPlatform::Discord => "Discord", ChannelPlatform::Telegram => "Telegram" };
    let t = c.display_name.as_deref().or(c.external_scope_id.as_deref()).unwrap_or(&c.connection_id);
    format!("{p} ({t})")
}
fn choose_oauth_conn_id(pending: &str, remote: &str, hint: &str, fallback: &str) -> String {
    if !pending.is_empty() { pending.to_owned() } else if !remote.is_empty() && remote != hint { remote.to_owned() } else { fallback.to_owned() }
}
fn non_empty(v: Option<&str>) -> Option<&str> { v.map(str::trim).filter(|s| !s.is_empty()) }
fn short_id() -> String { uuid::Uuid::new_v4().simple().to_string()[..12].to_owned() }
fn now_ms() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64 }

fn map_bridge_err(err: BridgeError) -> UnifiedChannelError {
    use BridgeError::*;
    match err {
        OAuthStateNotFound | OAuthStateExpired | OAuthPlatformMismatch => UnifiedChannelError::InvalidState,
        InvalidRequest(m) | InvalidConfig(m) => UnifiedChannelError::InvalidRequest(m),
        other => UnifiedChannelError::Upstream(other.to_string()),
    }
}
fn map_slack_err(slack: &SlackChannelManager, cid: &str, err: SlackManagerError) -> UnifiedChannelError {
    let m = slack.redact_error(cid, &err.to_string());
    match err {
        SlackManagerError::ConnectionNotFound(_) => UnifiedChannelError::NotFound(m),
        SlackManagerError::ConnectionDisabled(_) => UnifiedChannelError::NotAvailable(m),
        SlackManagerError::Lease(_) => UnifiedChannelError::NotAllowed(m),
        e if e.is_invalid_request() => UnifiedChannelError::InvalidRequest(m),
        _ => UnifiedChannelError::Internal(m),
    }
}
fn map_discord_err(err: DiscordManagerError) -> UnifiedChannelError {
    use DiscordManagerError::*;
    let m = goat2_secret_redaction::redact_text(&err.to_string());
    match err {
        ConnectionNotFound(_) => UnifiedChannelError::NotFound(m),
        ConnectionDisabled(_) => UnifiedChannelError::NotAvailable(m),
        Lease(_) => UnifiedChannelError::NotAllowed(m),
        Api(_) => UnifiedChannelError::Upstream(m),
        Store(_) | SecretStore(_) => UnifiedChannelError::Internal(m),
        _ => UnifiedChannelError::InvalidRequest(m),
    }
}
fn map_telegram_err(err: TelegramManagerError) -> UnifiedChannelError {
    use TelegramManagerError::*;
    let m = goat2_secret_redaction::redact_text(&err.to_string());
    match err {
        ConnectionNotFound(_) => UnifiedChannelError::NotFound(m),
        ConnectionDisabled(_) => UnifiedChannelError::NotAvailable(m),
        Lease(_) => UnifiedChannelError::NotAllowed(m),
        Api(_) => UnifiedChannelError::Upstream(m),
        Store(_) | SecretStore(_) => UnifiedChannelError::Internal(m),
        _ => UnifiedChannelError::InvalidRequest(m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discord::{
        DiscordApiClient, DiscordBotIdentity, DiscordGatewayBotInfo, DiscordOutboundFile,
        DiscordRestError, DiscordSendMessageRequest, SecretToken, SendOutcome,
    };
    use crate::telegram::TelegramBotApiClient;
    use axum::{Json, Router, http::StatusCode, http::Uri, routing::{any, post}};
    use goat2_contracts::{ChannelAuthMode, ChannelCredentialsInput, ChannelScope, RuntimeMode, SecretPlaintext};
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct FakeDiscordApi;
    #[async_trait]
    impl DiscordApiClient for FakeDiscordApi {
        async fn verify_bot_token(&self, _: &SecretToken) -> Result<DiscordBotIdentity, DiscordRestError> {
            Ok(DiscordBotIdentity { bot_user_id: "9001".into(), username: "GoatDiscord".into(), discriminator: None, global_name: None })
        }
        async fn get_gateway_bot(&self, _: &SecretToken) -> Result<DiscordGatewayBotInfo, DiscordRestError> {
            Ok(DiscordGatewayBotInfo { url: "wss://gateway.discord.gg".into(), shards: 1, session_start_limit: None })
        }
        async fn list_guild_channels(&self, _: &SecretToken, _: &str) -> Result<Vec<ChannelScopeOption>, DiscordRestError> {
            Ok(vec![ChannelScopeOption { id: "C1".into(), name: "general".into(), is_private: false, is_member: true, kind: Some("text".into()) }])
        }
        async fn send_message(&self, _: &SecretToken, _: &DiscordSendMessageRequest) -> SendOutcome { SendOutcome::Delivered { message_id: "m1".into() } }
        async fn send_message_with_file(&self, _: &SecretToken, _: &str, _: Option<&str>, _: Option<&str>, _: &DiscordOutboundFile) -> SendOutcome { SendOutcome::Delivered { message_id: "m2".into() } }
        async fn send_interaction_followup_with_file(&self, _: &str, _: &str, _: Option<&str>, _: &DiscordOutboundFile) -> SendOutcome { SendOutcome::Delivered { message_id: "m3".into() } }
        async fn trigger_typing(&self, _: &SecretToken, _: &str) -> Result<(), DiscordRestError> { Ok(()) }
        async fn add_reaction(&self, _: &SecretToken, _: &str, _: &str, _: &str) -> Result<(), DiscordRestError> { Ok(()) }
        async fn remove_own_reaction(&self, _: &SecretToken, _: &str, _: &str, _: &str) -> Result<(), DiscordRestError> { Ok(()) }
    }

    async fn make_mgr(dir: &std::path::Path, fail_unbind: Arc<AtomicBool>) -> UnifiedBotChannelsManager {
        let b_app = Router::new().fallback(post(move |uri: Uri, Json(b): Json<Value>| {
            let fail = fail_unbind.clone();
            async move {
                match uri.path() {
                    "/v1/channels/slack/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://slack.com/oauth/v2/authorize","expiresAt":1_900_000_000u64}))),
                    "/v1/channels/discord/oauth/init" => (StatusCode::OK, Json(json!({"authorizeUrl":"https://discord.com/oauth2/authorize","expiresAt":1_900_000_000u64}))),
                    "/v1/channels/telegram/deeplink/start" => (StatusCode::OK, Json(json!({"deepLinkUrl":"https://t.me/GoatBot?start=n1","nonce":"n1","expiresAt":1_900_000_000u64}))),
                    "/v1/channels/oauth/redeem" if b["handoffCode"].as_str().unwrap_or("").starts_with("slack-") => {
                        let (team, name) = if b["handoffCode"] == "slack-2" { ("T_BETA", "Beta") } else { ("T_ACME", "Acme") };
                        (StatusCode::OK, Json(json!({"handoff":{"platform":"slack","connectionId":"","teamId":team,"teamName":name,"botUserId":"U_BOT","botToken":"xoxb-CANARY","refreshToken":"xoxe-CANARY","expiresIn":3600,"scope":"chat:write"}})))
                    }
                    "/v1/channels/oauth/redeem" => (StatusCode::OK, Json(json!({"handoff":{"platform":"discord","connectionId":"","guildId":"G_42","guildName":"Acme Guild","botUserId":"D_BOT"}}))),
                    "/v1/channels/bindings/unbind" if fail.load(Ordering::SeqCst) => (StatusCode::BAD_GATEWAY, Json(json!({"error":"bridge_down","message":"offline"}))),
                    "/v1/channels/bindings/unbind" => (StatusCode::OK, Json(json!({"ok":true}))),
                    _ => (StatusCode::NOT_FOUND, Json(json!({"error":"not_found"}))),
                }
            }
        }));
        let bl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let b_addr = bl.local_addr().unwrap();
        tokio::spawn(async move { let _ = axum::serve(bl, b_app).await; });
        let tg_app = Router::new().fallback(any(|| async { Json(json!({"ok":true,"result":{"id":777,"is_bot":true,"first_name":"TG","username":"GoatTgBot"}})) }));
        let tl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let t_addr = tl.local_addr().unwrap();
        tokio::spawn(async move { let _ = axum::serve(tl, tg_app).await; });
        let sd = dir.join("channels/slack");
        let td = dir.join("channels/telegram");
        UnifiedBotChannelsManager::with_parts(
            Arc::new(SlackChannelManager::open_at(&sd, sd.join("secrets"), Arc::new(InMemoryControlLeaseBackend::new())).unwrap()),
            Arc::new(SlackOAuthTokenStore::open(sd.join("secrets")).unwrap()),
            Arc::new(DiscordChannelManager::open_at(dir, dir.join("channels/discord/secrets"), Arc::new(FakeDiscordApi), Arc::new(InMemoryDiscordLeaseBackend::new())).unwrap()),
            Arc::new(TelegramChannelManager::open_at(&td, td.join("secrets"), Arc::new(InMemoryControlLeaseBackend::new())).unwrap().with_api_client(TelegramBotApiClient::new(format!("http://{t_addr}")))),
            Arc::new(PendingChannelOAuthStore::default()),
            BridgeHttpClient::new(BridgeClientConfig::from_base_url(&format!("http://{b_addr}")).unwrap()).unwrap(),
            dir.to_path_buf(),
        )
    }

    #[tokio::test]
    async fn unified_multi_platform_lifecycle_oauth_and_failsafe_remove() {
        let dir = tempfile::tempdir().unwrap();
        let fail_unbind = Arc::new(AtomicBool::new(false));
        let mgr = make_mgr(dir.path(), fail_unbind.clone()).await;
        let ctx = ChannelOpContext { entitlement_jwt: Some("jwt-1".into()), node_id: Some("node-1".into()), local_host_base_url: Some("http://127.0.0.1:4242".into()), holder_machine_id: Some("m1".into()), slack_bridge: None };
        assert!(matches!(mgr.handle_op(BotChannelOp::StartOAuth { platform: ChannelPlatform::Slack, connection_id: None, target_bot_id: None, callback_origin: None, client_surface: None }, ChannelOpContext::default()).await, Err(UnifiedChannelError::NotAllowed(_))));
        let BotChannelResult::OAuthStart { oauth_start: s1 } = mgr.handle_op(BotChannelOp::StartOAuth { platform: ChannelPlatform::Slack, connection_id: None, target_bot_id: Some(BotId::new("goat")), callback_origin: None, client_surface: None }, ctx.clone()).await.unwrap() else { panic!() };
        assert_eq!(mgr.complete_loopback_callback(Some(&s1.state), Some("slack-1"), Some("slack"), ctx.clone()).await.unwrap(), "Slack (Acme)");
        let BotChannelResult::OAuthStart { oauth_start: s2 } = mgr.handle_op(BotChannelOp::StartOAuth { platform: ChannelPlatform::Slack, connection_id: None, target_bot_id: None, callback_origin: Some("manual".into()), client_surface: None }, ctx.clone()).await.unwrap() else { panic!() };
        mgr.handle_op(BotChannelOp::CompleteOAuth { platform: ChannelPlatform::Slack, state: s2.state, handoff_code: SecretPlaintext::new("slack-2") }, ctx.clone()).await.unwrap();
        let BotChannelResult::OAuthStart { oauth_start: d1 } = mgr.handle_op(BotChannelOp::StartOAuth { platform: ChannelPlatform::Discord, connection_id: None, target_bot_id: None, callback_origin: None, client_surface: None }, ctx.clone()).await.unwrap() else { panic!() };
        assert_eq!(mgr.complete_loopback_callback(Some(&d1.state), Some("disc-1"), None, ctx.clone()).await.unwrap(), "Discord (Acme Guild)");
        let BotChannelResult::OAuthStart { oauth_start: tg_st } = mgr.handle_op(BotChannelOp::StartOAuth { platform: ChannelPlatform::Telegram, connection_id: Some("tg-managed".into()), target_bot_id: Some(BotId::new("goat")), callback_origin: None, client_surface: None }, ctx.clone()).await.unwrap() else { panic!() };
        mgr.handle_op(BotChannelOp::CompleteOAuth { platform: ChannelPlatform::Telegram, state: tg_st.state, handoff_code: SecretPlaintext::new(r#"{"chatId":"10042","chatTitle":"Ops"}"#) }, ctx.clone()).await.unwrap();
        mgr.handle_op(BotChannelOp::ConfigureByob { platform: ChannelPlatform::Telegram, connection_id: Some("tg-1".into()), enabled: true, auth_mode: Some(ChannelAuthMode::Linked), unlinked_runtime_mode_ceiling: None, channel_scope: Some(ChannelScope::All), allowed_scope_ids: None, bot_bindings: None, credentials: Some(ChannelCredentialsInput { bot_token: Some(SecretPlaintext::new("123456:ABCDEF_CANARY")), ..Default::default() }) }, ctx.clone()).await.unwrap();
        let BotChannelResult::Connections { connections } = mgr.handle_op(BotChannelOp::ListConnections { platform: None }, ctx.clone()).await.unwrap() else { panic!() };
        assert_eq!(connections.len(), 5);
        let BotChannelResult::Connection { connection: upd, .. } = mgr.handle_op(BotChannelOp::UpdateRouting { platform: ChannelPlatform::Slack, connection_id: "slack-T_ACME".into(), enabled: Some(true), auth_mode: Some(ChannelAuthMode::Workspace), unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired), channel_scope: Some(ChannelScope::Listed), allowed_scope_ids: Some(vec!["C1".into()]), bot_bindings: None }, ctx.clone()).await.unwrap() else { panic!() };
        assert_eq!(upd.auth_mode, ChannelAuthMode::Workspace);
        let BotChannelResult::Ping { ping, .. } = mgr.handle_op(BotChannelOp::TestPing { platform: ChannelPlatform::Slack, connection_id: "slack-T_ACME".into() }, ctx.clone()).await.unwrap() else { panic!() };
        assert!(ping.ok);
        mgr.handle_op(BotChannelOp::Reconnect { platform: ChannelPlatform::Discord, connection_id: "discord-G_42".into() }, ctx.clone()).await.unwrap();
        let BotChannelResult::Scopes { scopes } = mgr.handle_op(BotChannelOp::ListScopes { platform: ChannelPlatform::Telegram, connection_id: "tg-managed".into() }, ctx.clone()).await.unwrap() else { panic!() };
        assert!(!scopes.is_empty());
        for (p, id) in [(ChannelPlatform::Slack, "slack-T_ACME"), (ChannelPlatform::Discord, "discord-G_42"), (ChannelPlatform::Telegram, "tg-1")] {
            let BotChannelResult::LinkCode { link_code } = mgr.handle_op(BotChannelOp::IssueLinkCode { platform: p, connection_id: id.into() }, ctx.clone()).await.unwrap() else { panic!() };
            assert!(!link_code.code.is_empty());
            mgr.handle_op(BotChannelOp::UnlinkUser { platform: p, connection_id: id.into(), external_user_id: "U9".into() }, ctx.clone()).await.unwrap();
        }
        let BotChannelResult::Connection { connection: disc, .. } = mgr.handle_op(BotChannelOp::Disconnect { platform: ChannelPlatform::Telegram, connection_id: "tg-1".into() }, ctx.clone()).await.unwrap() else { panic!() };
        assert!(!disc.enabled);
        fail_unbind.store(true, Ordering::SeqCst);
        let BotChannelResult::Removed { remote_revoke_warning, .. } = mgr.handle_op(BotChannelOp::RemoveConnection { platform: ChannelPlatform::Discord, connection_id: "discord-G_42".into() }, ctx.clone()).await.unwrap() else { panic!() };
        assert!(remote_revoke_warning.is_some() && mgr.discord().get_connection("discord-G_42").unwrap().is_none());
        let BotChannelResult::Removed { remote_revoke_warning: sw, .. } = mgr.handle_op(BotChannelOp::RemoveConnection { platform: ChannelPlatform::Slack, connection_id: "slack-T_ACME".into() }, ctx.clone()).await.unwrap() else { panic!() };
        assert!(sw.is_some() && mgr.slack_oauth().load("slack-T_ACME").unwrap().is_none());
        let BotChannelResult::Removed { remote_revoke_warning: tw, .. } = mgr.handle_op(BotChannelOp::RemoveConnection { platform: ChannelPlatform::Telegram, connection_id: "tg-managed".into() }, ctx).await.unwrap() else { panic!() };
        assert!(tw.is_some() && mgr.telegram().get_connection("tg-managed").unwrap().is_none());
    }
}
