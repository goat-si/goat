//! Unified multi-platform bot channel orchestration (Slack multi-workspace OAuth v2 + Socket Mode
//! BYOB, Discord Managed OAuth2 + BYOB, Telegram 1-Click Deep-Link + BYOB).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use goat2_contracts::{
    BotChannelOp, BotChannelResult, BotId, ChannelConnectionConfig, ChannelConnectionMode,
    ChannelConnectionStatus, ChannelLinkCodeView, ChannelLinkedUserView, ChannelPingView,
    ChannelPlatform, ChannelScopeOption, RuntimeMode, SlackConnectionConfig,
};
use goat2_host_kit::http_guard::CHANNEL_OAUTH_CALLBACK_PATH;
use goat2_host_kit::push::{credentials as push_creds, sign::PushSigner, sign::node_id};

use crate::bridge_client::{
    BridgeClientConfig, BridgeError, BridgeHttpClient, DEFAULT_CHANNELS_BRIDGE_URL,
    PendingChannelOAuth, PendingChannelOAuthStore, PendingOAuthAck, RedeemedOAuthGrant,
};
use crate::discord::{
    DiscordBridgeUnbinder, DiscordChannelManager, DiscordCompleteOAuthRequest,
    DiscordConfigureByobRequest, DiscordManagerError, DiscordRestClient,
    DiscordUpdateRoutingRequest, InMemoryDiscordLeaseBackend,
};
use crate::sidecar_bridge::{SidecarAppEventSink, SidecarBridge};
use crate::slack::lease::InMemoryControlLeaseBackend;
use crate::slack::{
    SLACK_OWNER_ACCOUNT_ID, SlackChannelManager, SlackConfigureRequest, SlackCredentialsUpdate,
    SlackManagerError, slack_to_unified_config, to_slack_auth_mode, to_slack_bindings,
    to_slack_scope,
};
use crate::slack_bridge::rfc3339;
use crate::slack_native::validate::is_slack_id;
use crate::slack_native::web_api::SLACK_API_BASE_URL;
use crate::slack_oauth::{
    DEFAULT_SLACK_CONNECTION_ID, SlackOAuthTokenBundle, SlackOAuthTokenStore,
};
use crate::telegram::{
    TelegramChannelManager, TelegramCompleteDeeplinkRequest, TelegramConfigureByobRequest,
    TelegramManagerError, TelegramUpdateRoutingRequest,
};
use crate::unified_runtime::{UnifiedChannelInboundSink, UnifiedChannelSupervisor};
use crate::util::short_id;
// Kept at this path: the channel modules and their tests read the clock as `crate::unified_manager::now_ms`.
pub(super) use crate::util::now_ms;

#[path = "unified_manager_slack.rs"]
mod slack_ping;
#[cfg(test)]
#[path = "unified_manager_tests.rs"]
mod tests;

const SLACK_LINK_CODE_TTL_MS: u64 = crate::link_revocation::MAX_LINK_CODE_TTL_MS;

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
    /// The provider declined a transaction this host started (reported only after the transaction was found).
    #[error("Channel authorization was declined")]
    OAuthDenied,
    #[error("{0}")]
    Upstream(String),
    #[error("{0}")]
    Internal(String),
}

#[async_trait]
pub trait SlackRuntimeBridge: Send + Sync {
    async fn start_bridge(&self, connection_id: &str, reconnect: bool) -> Result<(), String>;
    async fn stop_bridge(&self, connection_id: &str, reason: &str);
    async fn list_channels(
        &self,
        connection_id: &str,
    ) -> Result<Vec<ChannelScopeOption>, UnifiedChannelError>;
}

/// A browser callback that reached the host's loopback route (`GET /api/channels/oauth/callback`).
#[derive(Clone, Copy, Default)]
pub struct LoopbackOAuthCallback<'a> {
    /// The host's own state (older bridges, hand-built links).
    pub state: Option<&'a str>,
    /// The bridge's transaction reference (`stateJti`), what current bridges send instead of `state`.
    pub state_ref: Option<&'a str>,
    pub handoff: Option<&'a str>,
    pub platform: Option<&'a str>,
    /// A provider error relayed with the callback; believed only for a transaction this host started.
    pub error: Option<&'a str>,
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
    pub(super) slack: Arc<SlackChannelManager>,
    pub(super) slack_oauth: Arc<SlackOAuthTokenStore>,
    discord: Arc<DiscordChannelManager>,
    /// The Discord REST client the connections use, shared by the agent tools (one rate limiter).
    discord_rest: Option<Arc<DiscordRestClient>>,
    telegram: Arc<TelegramChannelManager>,
    pending_oauth: Arc<PendingChannelOAuthStore>,
    bridge_http: BridgeHttpClient,
    pub(super) slack_api_base: String,
    data_dir: PathBuf,
    holder_id: String,
    supervisor: UnifiedChannelSupervisor,
    /// Loopback sidecar slots; `None` when their state could not open (ops then say so).
    sidecars: Option<Arc<SidecarBridge>>,
}

impl UnifiedBotChannelsManager {
    pub fn open(
        data_dir: PathBuf,
        slack: Arc<SlackChannelManager>,
    ) -> Result<Self, UnifiedChannelError> {
        let ie =
            |t: &str, e: &dyn std::fmt::Display| UnifiedChannelError::Internal(format!("{t}: {e}"));
        let slack_oauth = Arc::new(
            SlackOAuthTokenStore::open(data_dir.join("channels/slack/secrets"))
                .map_err(|e| ie("slack oauth", &e))?,
        );
        let d_api = Arc::new(DiscordRestClient::new().map_err(|e| ie("discord rest", &e))?);
        let discord = Arc::new(
            DiscordChannelManager::open_at(
                &data_dir,
                data_dir.join("channels/discord/secrets"),
                d_api.clone(),
                Arc::new(InMemoryDiscordLeaseBackend::new()),
            )
            .map_err(|e| ie("discord", &e))?,
        );
        let tg = data_dir.join("channels/telegram");
        let telegram = Arc::new(
            TelegramChannelManager::open_at(
                &tg,
                tg.join("secrets"),
                Arc::new(InMemoryControlLeaseBackend::new()),
            )
            .map_err(|e| ie("telegram", &e))?,
        );
        let cfg = BridgeClientConfig::from_env().unwrap_or_else(|_| BridgeClientConfig {
            http_base_url: DEFAULT_CHANNELS_BRIDGE_URL.to_owned(),
            ws_url: "wss://channels.trygoat.ai/v1/host/connect".to_owned(),
        });
        let bridge_http = BridgeHttpClient::new(cfg).map_err(|e| ie("bridge", &e))?;
        let pending_oauth = Arc::new(
            PendingChannelOAuthStore::open(data_dir.join("channels/pending_oauth.json"))
                .map_err(|e| ie("pending oauth", &e))?,
        );
        let mut manager = Self::with_parts(
            slack,
            slack_oauth,
            discord,
            telegram,
            pending_oauth,
            bridge_http,
            data_dir,
        );
        manager.discord_rest = Some(d_api);
        Ok(manager)
    }

    #[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason dependency-injection constructor
    pub fn with_parts(
        slack: Arc<SlackChannelManager>,
        slack_oauth: Arc<SlackOAuthTokenStore>,
        discord: Arc<DiscordChannelManager>,
        telegram: Arc<TelegramChannelManager>,
        pending_oauth: Arc<PendingChannelOAuthStore>,
        bridge_http: BridgeHttpClient,
        data_dir: PathBuf,
    ) -> Self {
        let holder_id = format!("host-{}", uuid::Uuid::new_v4());
        let slack_api_base = SLACK_API_BASE_URL.to_owned();
        let sidecars = match SidecarBridge::open(&data_dir) {
            Ok(bridge) => Some(bridge),
            Err(err) => {
                tracing::warn!(%err, "sidecar slots did not open");
                None
            }
        };
        let app_event_sink = slack.app_event_sink_slot();
        let supervisor = UnifiedChannelSupervisor::new(
            slack.clone(),
            slack_oauth.clone(),
            discord.clone(),
            telegram.clone(),
            pending_oauth.clone(),
            bridge_http.clone(),
            slack_api_base.clone(),
            data_dir.clone(),
            holder_id.clone(),
            app_event_sink,
        );
        Self {
            discord_rest: None,
            slack,
            slack_oauth,
            discord,
            telegram,
            pending_oauth,
            bridge_http,
            slack_api_base,
            data_dir,
            holder_id,
            supervisor,
            sidecars,
        }
    }

    pub fn with_slack_api_base(mut self, base: impl Into<String>) -> Self {
        let base = base.into().trim_end_matches('/').to_owned();
        self.slack_api_base = base.clone();
        self.supervisor.set_slack_api_base(base);
        self
    }
    pub fn with_outbox_flush_interval(mut self, interval: Duration) -> Self {
        self.supervisor.set_outbox_flush_interval(interval);
        self
    }
    pub fn with_telegram_poll_timeout_secs(mut self, timeout_secs: Option<u32>) -> Self {
        self.supervisor.set_telegram_poll_timeout_secs(timeout_secs);
        self
    }

    pub fn slack(&self) -> &Arc<SlackChannelManager> {
        &self.slack
    }
    pub fn slack_oauth(&self) -> &Arc<SlackOAuthTokenStore> {
        &self.slack_oauth
    }
    pub fn discord(&self) -> &Arc<DiscordChannelManager> {
        &self.discord
    }
    pub fn discord_tools(&self) -> crate::discord::tools::DiscordToolRuntime<'_> {
        crate::discord::tools::DiscordToolRuntime::new(&self.discord, self.discord_rest.as_deref())
            .with_managed(&self.supervisor)
    }
    pub fn telegram_tools(&self) -> crate::telegram::tools::TelegramToolRuntime<'_> {
        crate::telegram::tools::TelegramToolRuntime::new(&self.telegram, &self.supervisor)
    }
    pub fn telegram(&self) -> &Arc<TelegramChannelManager> {
        &self.telegram
    }
    pub fn pending_oauth(&self) -> &Arc<PendingChannelOAuthStore> {
        &self.pending_oauth
    }
    pub fn supervisor(&self) -> &UnifiedChannelSupervisor {
        &self.supervisor
    }
    /// The loopback sidecar slots, when their state opened.
    pub fn sidecars(&self) -> Option<&Arc<SidecarBridge>> {
        self.sidecars.as_ref()
    }
    /// Installs the consumer of gated non-message sidecar events.
    pub fn set_sidecar_app_event_sink(&self, sink: Arc<dyn SidecarAppEventSink>) {
        if let Some(bridge) = &self.sidecars {
            bridge.set_app_event_sink(sink);
        }
    }
    fn sidecar_bridge(&self) -> Result<&Arc<SidecarBridge>, UnifiedChannelError> {
        self.sidecars.as_ref().ok_or_else(|| {
            UnifiedChannelError::NotAvailable("Sidecar slots are not available on this host".into())
        })
    }
    pub fn has_managed_connections(&self) -> bool {
        self.supervisor.has_managed_connections()
    }
    /// Whether Slack, Discord and Telegram each have a connection that works right now. One that is
    /// switched on but still connecting, dropped or failing does not count.
    pub fn connected_channel_flags(&self) -> (bool, bool, bool) {
        let connected = |platform| {
            matches!(
                self.list_connections(Some(platform)),
                Ok(BotChannelResult::Connections { connections })
                    if connections.iter().any(|c| {
                        c.enabled && c.status == ChannelConnectionStatus::Connected
                    })
            )
        };
        (
            connected(ChannelPlatform::Slack),
            connected(ChannelPlatform::Discord),
            connected(ChannelPlatform::Telegram),
        )
    }
    pub fn start(&self, sink: Arc<dyn UnifiedChannelInboundSink>) {
        self.supervisor.start(sink.clone());
        if let Some(bridge) = &self.sidecars {
            bridge.start(sink);
        }
    }
    pub fn set_app_event_sink(&self, sink: Arc<dyn crate::app_event_sink::AppEventSink>) {
        self.supervisor.set_app_event_sink(sink);
    }
    pub async fn shutdown(&self) {
        self.supervisor.shutdown().await;
        if let Some(bridge) = &self.sidecars {
            bridge.shutdown().await;
        }
    }

    pub async fn handle_op(
        &self,
        op: BotChannelOp,
        ctx: ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        use BotChannelOp::*;
        if op_platform(&op) == Some(ChannelPlatform::Sidecar) {
            return Err(sidecar_connection_op_error());
        }
        match op {
            ListConnections { platform } => self.list_connections(platform),
            GetConnection {
                platform,
                connection_id,
            } => self.get_connection(platform, &connection_id),
            StartOAuth {
                platform,
                connection_id,
                target_bot_id,
                callback_origin,
                ..
            } => {
                self.start_oauth(
                    platform,
                    connection_id,
                    target_bot_id,
                    callback_origin,
                    &ctx,
                )
                .await
            }
            CompleteOAuth {
                platform,
                state,
                handoff_code,
            } => {
                self.complete_oauth(platform, &state, handoff_code.as_str(), &ctx)
                    .await
            }
            ConfigureByob { .. } => self.configure_byob(op, &ctx).await,
            UpdateRouting { .. } => self.update_routing(op, &ctx).await,
            TestPing {
                platform,
                connection_id,
            } => self.test_ping(platform, &connection_id).await,
            Reconnect {
                platform,
                connection_id,
            } => self.reconnect(platform, &connection_id, &ctx).await,
            Disconnect {
                platform,
                connection_id,
            } => self.disconnect(platform, &connection_id, &ctx).await,
            RemoveConnection {
                platform,
                connection_id,
            } => self.remove_connection(platform, &connection_id, &ctx).await,
            IssueLinkCode {
                platform,
                connection_id,
            } => self.issue_link_code(platform, &connection_id),
            UnlinkUser {
                platform,
                connection_id,
                external_user_id,
            } => self.unlink_user(platform, &connection_id, &external_user_id),
            ListScopes {
                platform,
                connection_id,
            } => self.list_scopes(platform, &connection_id, &ctx).await,
            ListSidecarSlots => Ok(self.sidecar_bridge()?.list_slots()),
            UpsertSidecarSlot { slot } => self.sidecar_bridge()?.upsert_slot(slot).await,
            ReconnectSidecarSlot { slot_id } => {
                self.sidecar_bridge()?.reconnect_slot(&slot_id).await
            }
            StopAndRestartSidecarSlot { slot_id } => {
                self.sidecar_bridge()?.stop_and_restart_slot(&slot_id).await
            }
            RemoveSidecarSlot { slot_id } => self.sidecar_bridge()?.remove_slot(&slot_id).await,
        }
    }

    /// Completes a browser callback on the loopback route. The transaction is found first, by the host
    /// `state` or the bridge's `state_ref` (both must name the same entry when both are sent), so an unknown
    /// transaction fails as invalid state even when the callback carries a provider error (#5554). The
    /// handoff is always redeemed with the stored raw host state, never with the reference (#5583).
    pub async fn complete_loopback_callback(
        &self,
        cb: LoopbackOAuthCallback<'_>,
        ctx: ChannelOpContext,
    ) -> Result<String, UnifiedChannelError> {
        let pending = self.find_loopback_pending(&cb)?;
        if non_empty(cb.error).is_some() {
            return Err(UnifiedChannelError::OAuthDenied);
        }
        let handoff = non_empty(cb.handoff).ok_or_else(|| {
            UnifiedChannelError::InvalidRequest("Missing OAuth handoff code".into())
        })?;
        let (cfg, _) = self.complete_pending_oauth(pending, handoff, &ctx).await?;
        Ok(format_callback_label(&cfg))
    }

    fn find_loopback_pending(
        &self,
        cb: &LoopbackOAuthCallback<'_>,
    ) -> Result<PendingChannelOAuth, UnifiedChannelError> {
        let hint = match cb
            .platform
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("slack") => Some(ChannelPlatform::Slack),
            Some("discord") => Some(ChannelPlatform::Discord),
            Some("telegram") => Some(ChannelPlatform::Telegram),
            Some(_) => {
                return Err(UnifiedChannelError::InvalidRequest(
                    "Unsupported platform".into(),
                ));
            }
            None => None,
        };
        let (state, state_ref) = (non_empty(cb.state), non_empty(cb.state_ref));
        let store = &self.pending_oauth;
        let pending = match (state, state_ref) {
            (Some(s), _) => self.peek_pending(hint, |plat| match hint {
                Some(ChannelPlatform::Telegram) => store.peek_by_state_or_nonce(s, plat),
                _ => store.peek(s, plat),
            })?,
            (None, Some(r)) => {
                self.peek_pending(hint, |plat| store.peek_by_bridge_state_ref(r, plat))?
            }
            (None, None) => {
                return Err(UnifiedChannelError::InvalidRequest(
                    "Missing OAuth state".into(),
                ));
            }
        };
        if let (Some(_), Some(r)) = (state, state_ref)
            && pending.bridge_state_ref.as_deref() != Some(r)
        {
            return Err(UnifiedChannelError::InvalidState);
        }
        Ok(pending)
    }

    /// Looks a pending entry up on the hinted platform, or on each platform in turn without a hint.
    fn peek_pending(
        &self,
        hint: Option<ChannelPlatform>,
        peek: impl Fn(ChannelPlatform) -> Result<PendingChannelOAuth, BridgeError>,
    ) -> Result<PendingChannelOAuth, UnifiedChannelError> {
        if let Some(plat) = hint {
            return peek(plat).map_err(map_bridge_err);
        }
        for plat in [
            ChannelPlatform::Slack,
            ChannelPlatform::Discord,
            ChannelPlatform::Telegram,
        ] {
            match peek(plat) {
                Ok(p) => return Ok(p),
                Err(BridgeError::OAuthPlatformMismatch) => continue,
                Err(e) => return Err(map_bridge_err(e)),
            }
        }
        Err(UnifiedChannelError::InvalidState)
    }

    fn list_connections(
        &self,
        plat: Option<ChannelPlatform>,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let mut connections = Vec::new();
        if plat.is_none() || plat == Some(ChannelPlatform::Slack) {
            let rows = self
                .slack
                .list_connections(now_ms())
                .map_err(|e| map_slack_err(&self.slack, "", e))?;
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

    fn get_connection(
        &self,
        plat: ChannelPlatform,
        cid: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let nf = || UnifiedChannelError::NotFound(cid.to_owned());
        let (connection, linked_users) = match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => self.slack_connection_with_links(cid)?,
            ChannelPlatform::Discord => self
                .discord
                .get_connection(cid)
                .map_err(map_discord_err)?
                .ok_or_else(nf)?,
            ChannelPlatform::Telegram => self
                .telegram
                .get_connection(cid)
                .map_err(map_telegram_err)?
                .ok_or_else(nf)?,
        };
        Ok(BotChannelResult::Connection {
            connection,
            linked_users,
        })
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
        let cb = resolve_callback_target(
            plat,
            callback_origin.as_deref(),
            ctx.local_host_base_url.as_deref(),
        );
        let (jwt, nid) = self.require_bridge_auth(ctx)?;
        let pkce = matches!(plat, ChannelPlatform::Slack | ChannelPlatform::Discord);
        let p = self
            .pending_oauth
            .issue(plat, req_id, target_bot_id.clone(), &cb, pkce)
            .map_err(map_bridge_err)?;
        let hint = if !req_id.is_empty() {
            req_id
        } else {
            default_oauth_hint(plat)
        };
        let oauth_start = match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack | ChannelPlatform::Discord => {
                let init = self
                    .bridge_http
                    .init_oauth(
                        &jwt,
                        &nid,
                        plat,
                        hint,
                        &p.state,
                        &cb,
                        p.code_challenge.as_deref(),
                    )
                    .await
                    .map_err(map_bridge_err)?;
                // Stored before the authorize URL leaves the host: a browser callback names the
                // transaction only by this reference, so a start that cannot store it fails here.
                let attached = match init.state_ref.as_deref() {
                    Some(state_ref) => self
                        .pending_oauth
                        .attach_bridge_state_ref(&p.state, state_ref)
                        .map_err(map_bridge_err),
                    None if cb != "manual" => Err(UnifiedChannelError::Upstream(
                        "The channels bridge did not return a transaction reference (stateJti)"
                            .into(),
                    )),
                    None => Ok(()),
                };
                if let Err(e) = attached {
                    // Best effort: when storage itself failed, the entry simply expires.
                    let _ = self.pending_oauth.remove_by_state(&p.state);
                    return Err(e);
                }
                init.start
            }
            ChannelPlatform::Telegram => {
                let mut r = self
                    .bridge_http
                    .start_telegram_deeplink(
                        &jwt,
                        &nid,
                        hint,
                        target_bot_id.as_ref().map(|b| b.as_str()),
                    )
                    .await
                    .map_err(map_bridge_err)?;
                self.pending_oauth
                    .attach_bridge_nonce(&p.state, &r.state)
                    .map_err(map_bridge_err)?;
                r.state = p.state;
                self.supervisor.sync_bridge_runner();
                r
            }
        };
        Ok(BotChannelResult::OAuthStart { oauth_start })
    }

    async fn complete_oauth(
        &self,
        plat: ChannelPlatform,
        state: &str,
        handoff: &str,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let (Some(s), Some(h)) = (non_empty(Some(state)), non_empty(Some(handoff))) else {
            return Err(UnifiedChannelError::InvalidRequest(
                "state and handoffCode required".into(),
            ));
        };
        let pending = match plat {
            ChannelPlatform::Telegram => self.pending_oauth.peek_by_state_or_nonce(s, plat),
            _ => self.pending_oauth.peek(s, plat),
        }
        .map_err(map_bridge_err)?;
        let (connection, linked_users) = self.complete_pending_oauth(pending, h, ctx).await?;
        Ok(BotChannelResult::Connection {
            connection,
            linked_users,
        })
    }

    async fn complete_pending_oauth(
        &self,
        p: PendingChannelOAuth,
        handoff: &str,
        ctx: &ChannelOpContext,
    ) -> Result<(ChannelConnectionConfig, Vec<ChannelLinkedUserView>), UnifiedChannelError> {
        let (jwt, nid) = self.require_bridge_auth(ctx)?;
        // If local commit already succeeded earlier and only bridge /ack or local removal failed,
        // skip /redeem (which may already be 409) and reconcile directly via idempotent /ack!
        if let Some(ack) = p.committed_ack.clone() {
            self.bridge_http
                .ack_oauth(&jwt, &nid, p.platform, &ack.handoff_code, &ack.ack_state)
                .await
                .map_err(map_bridge_err)?;
            self.pending_oauth
                .remove_by_state(&p.state)
                .map_err(map_bridge_err)?;
            let res = self.load_connection_with_links(p.platform, &ack.connection_id)?;
            self.supervisor
                .sync_connection(p.platform, &res.0.connection_id);
            return Ok(res);
        }

        let ack_state = match p.platform {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack | ChannelPlatform::Discord => p.state.clone(),
            ChannelPlatform::Telegram => p
                .bridge_nonce
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(UnifiedChannelError::InvalidState)?
                .to_owned(),
        };
        // Two-phase host-bound commit: bridge /redeem is idempotent for this host until /ack,
        // so plaintext Slack tokens are NEVER written to pending_oauth.json (only AES-256-GCM sealed
        // in SlackOAuthTokenStore), and any interruption before local commit replays safely.
        let grant = self
            .bridge_http
            .redeem_oauth(
                &jwt,
                &nid,
                p.platform,
                handoff,
                &ack_state,
                matches!(
                    p.platform,
                    ChannelPlatform::Slack | ChannelPlatform::Discord
                )
                .then_some(p.code_verifier.as_deref())
                .flatten(),
            )
            .await
            .map_err(map_bridge_err)?;

        let res = match (p.platform, grant) {
            (
                ChannelPlatform::Slack,
                RedeemedOAuthGrant::Slack {
                    connection_id,
                    team_id,
                    team_name,
                    bot_user_id,
                    authed_user_id,
                    bot_token,
                    refresh_token,
                    expires_at_ms,
                    scopes,
                    ..
                },
            ) => {
                let cid = choose_oauth_conn_id(
                    &p.connection_id,
                    &connection_id,
                    "slack-oauth",
                    &format!("slack-{team_id}"),
                );
                let bundle = SlackOAuthTokenBundle {
                    connection_id: cid.clone(),
                    bot_token,
                    refresh_token,
                    expires_at_ms,
                    team_id: team_id.clone(),
                    team_name,
                    bot_user_id: bot_user_id.clone(),
                    scopes,
                };
                let tokens = self.slack_oauth.clone();
                let (slack, id, target) = (self.slack.clone(), cid.clone(), p.target_bot_id);
                tokio::task::spawn_blocking(move || {
                    let now = now_ms();
                    let cfg = slack.commit_oauth_connection(&bundle, Some(&tokens), target, now)?;
                    auto_link_slack_oauth_installer(
                        &slack,
                        &id,
                        &team_id,
                        cfg.bot_user_id.as_deref().or(bot_user_id.as_deref()),
                        authed_user_id.as_deref(),
                        now,
                    )?;
                    Ok::<_, SlackManagerError>(())
                })
                .await
                .map_err(|_| UnifiedChannelError::Internal("slack oauth task failed".into()))?
                .map_err(|e| map_slack_err(&self.slack, &cid, e))?;
                self.slack_connection_with_links(&cid)?
            }
            (
                ChannelPlatform::Discord,
                RedeemedOAuthGrant::Discord {
                    connection_id,
                    guild_id,
                    guild_name,
                    bot_handle,
                    bot_user_id,
                    authed_user_id,
                    authed_username,
                    ..
                },
            ) => {
                let cid = choose_oauth_conn_id(
                    &p.connection_id,
                    &connection_id,
                    "discord-oauth",
                    &format!("discord-{guild_id}"),
                );
                let linked_account = authed_user_id
                    .as_ref()
                    .map(|_| SLACK_OWNER_ACCOUNT_ID.to_owned());
                self.discord
                    .complete_oauth_managed(DiscordCompleteOAuthRequest {
                        connection_id: cid.clone(),
                        guild_id,
                        guild_name,
                        bot_user_id,
                        bot_handle,
                        target_bot_id: p.target_bot_id,
                        linked_external_user_id: authed_user_id,
                        linked_external_username: authed_username,
                        linked_goat_account_id: linked_account,
                        now_ms: now_ms(),
                    })
                    .map_err(map_discord_err)?;
                self.discord
                    .get_connection(&cid)
                    .map_err(map_discord_err)?
                    .ok_or(UnifiedChannelError::NotFound(cid))?
            }
            (
                ChannelPlatform::Telegram,
                RedeemedOAuthGrant::Telegram {
                    connection_id,
                    chat_id,
                    telegram_user_id,
                    chat_title,
                    bot_id,
                    bot_username,
                    ..
                },
            ) => {
                let cid = choose_oauth_conn_id(
                    &p.connection_id,
                    &connection_id,
                    "telegram-managed",
                    &format!("telegram-{chat_id}"),
                );
                let linked_account = telegram_user_id
                    .as_ref()
                    .map(|_| SLACK_OWNER_ACCOUNT_ID.to_owned());
                let cfg = self
                    .telegram
                    .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
                        connection_id: Some(cid),
                        chat_id,
                        chat_title,
                        bot_id,
                        bot_username,
                        target_bot_id: p.target_bot_id,
                        linked_external_user_id: telegram_user_id,
                        linked_goat_account_id: linked_account,
                        now_ms: now_ms(),
                    })
                    .map_err(map_telegram_err)?;
                self.telegram
                    .get_connection(&cfg.connection_id)
                    .map_err(map_telegram_err)?
                    .ok_or(UnifiedChannelError::NotFound(cfg.connection_id))?
            }
            _ => {
                return Err(UnifiedChannelError::Upstream(
                    "unexpected grant type".into(),
                ));
            }
        };
        // Persist credential-free ack-pending checkpoint BEFORE calling /ack so a failed/dropped /ack
        // or failed remove_by_state retries idempotently (both on caller retry and in background tick).
        self.pending_oauth
            .mark_committed_ack(
                &p.state,
                PendingOAuthAck {
                    connection_id: res.0.connection_id.clone(),
                    handoff_code: handoff.to_owned(),
                    ack_state: ack_state.clone(),
                },
            )
            .map_err(map_bridge_err)?;
        self.supervisor
            .sync_connection(p.platform, &res.0.connection_id);
        let acknowledged = self
            .bridge_http
            .ack_oauth(&jwt, &nid, p.platform, handoff, &ack_state)
            .await
            .and_then(|_| self.pending_oauth.remove_by_state(&p.state));
        // The managed worker takes the new connection's lease, or retries a failed acknowledgement.
        self.supervisor.notify_outbox();
        acknowledged.map_err(map_bridge_err)?;
        Ok(res)
    }

    fn load_connection_with_links(
        &self,
        plat: ChannelPlatform,
        cid: &str,
    ) -> Result<(ChannelConnectionConfig, Vec<ChannelLinkedUserView>), UnifiedChannelError> {
        let nf = || UnifiedChannelError::NotFound(cid.to_owned());
        match plat {
            ChannelPlatform::Sidecar => Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => self.slack_connection_with_links(cid),
            ChannelPlatform::Discord => self
                .discord
                .get_connection(cid)
                .map_err(map_discord_err)?
                .ok_or_else(nf),
            ChannelPlatform::Telegram => self
                .telegram
                .get_connection(cid)
                .map_err(map_telegram_err)?
                .ok_or_else(nf),
        }
    }

    async fn configure_byob(
        &self,
        op: BotChannelOp,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let BotChannelOp::ConfigureByob {
            platform,
            connection_id,
            enabled,
            auth_mode,
            unlinked_runtime_mode_ceiling,
            channel_scope,
            allowed_scope_ids,
            bot_bindings,
            credentials,
        } = op
        else {
            return Err(UnifiedChannelError::Internal(
                "expected ConfigureByob".into(),
            ));
        };
        let cid = match platform {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                let cid = non_empty(connection_id.as_deref())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        if self.slack.list_connection_ids().is_empty() {
                            DEFAULT_SLACK_CONNECTION_ID.to_owned()
                        } else {
                            format!("slack-{}", short_id())
                        }
                    });
                if let Some(b) = &ctx.slack_bridge {
                    b.stop_bridge(&cid, "settings changed").await;
                }
                let req = SlackConfigureRequest {
                    connection_id: cid.clone(),
                    enabled,
                    credentials: credentials.map(|c| SlackCredentialsUpdate {
                        app_token: c.app_token.map(|s| s.as_str().to_owned()),
                        bot_token: c.bot_token.map(|s| s.as_str().to_owned()),
                        signing_secret: c.signing_secret.map(|s| s.as_str().to_owned()),
                        user_token: c.user_token.map(|s| s.as_str().to_owned()),
                        clear_user_token: false,
                        clear_credentials: c.clear_credentials,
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
                    if let Some(b) = &ctx.slack_bridge {
                        let _ = b.start_bridge(&cid, false).await;
                    }
                } else {
                    let _ = self
                        .slack
                        .stop_connection(&cid, &self.holder(ctx), now_ms());
                }
                cid
            }
            ChannelPlatform::Discord => {
                let cid = non_empty(connection_id.as_deref())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("discord-{}", short_id()));
                let (bot_token, public_key, clear_credentials) =
                    credentials.map_or((None, None, false), |c| {
                        (
                            c.bot_token.map(|s| s.as_str().to_owned()),
                            c.public_key.map(|s| s.as_str().to_owned()),
                            c.clear_credentials,
                        )
                    });
                self.discord
                    .configure_byob(DiscordConfigureByobRequest {
                        connection_id: cid,
                        enabled,
                        bot_token,
                        public_key,
                        clear_credentials,
                        guild_id: None,
                        guild_name: None,
                        auth_mode,
                        unlinked_runtime_mode_ceiling,
                        channel_scope,
                        allowed_scope_ids,
                        bot_bindings,
                    })
                    .await
                    .map_err(map_discord_err)?
                    .connection_id
            }
            ChannelPlatform::Telegram => {
                self.telegram
                    .configure_byob(TelegramConfigureByobRequest {
                        connection_id,
                        enabled,
                        auth_mode,
                        unlinked_runtime_mode_ceiling,
                        channel_scope,
                        allowed_scope_ids,
                        bot_bindings,
                        credentials,
                    })
                    .await
                    .map_err(map_telegram_err)?
                    .connection_id
            }
        };
        if enabled {
            self.supervisor.sync_connection(platform, &cid);
        } else {
            self.supervisor.stop_connection(platform, &cid).await;
        }
        self.get_connection(platform, &cid)
    }

    async fn update_routing(
        &self,
        op: BotChannelOp,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let BotChannelOp::UpdateRouting {
            platform,
            connection_id,
            enabled,
            auth_mode,
            unlinked_runtime_mode_ceiling,
            channel_scope,
            allowed_scope_ids,
            bot_bindings,
        } = op
        else {
            return Err(UnifiedChannelError::Internal(
                "expected UpdateRouting".into(),
            ));
        };
        match platform {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                if enabled == Some(false) {
                    self.supervisor.leave_live(platform, &connection_id).await;
                }
                let upd = self
                    .slack
                    .update_routing(
                        &connection_id,
                        enabled,
                        auth_mode.map(to_slack_auth_mode),
                        unlinked_runtime_mode_ceiling,
                        channel_scope.map(to_slack_scope),
                        allowed_scope_ids,
                        bot_bindings.map(to_slack_bindings),
                        now_ms(),
                    )
                    .map_err(|e| map_slack_err(&self.slack, &connection_id, e))?;
                if enabled == Some(false) {
                    if let Some(b) = &ctx.slack_bridge {
                        b.stop_bridge(&connection_id, "disabled").await;
                    }
                    let _ = self
                        .slack
                        .stop_connection(&connection_id, &self.holder(ctx), now_ms());
                } else if enabled == Some(true)
                    && upd.has_app_token
                    && let Some(b) = &ctx.slack_bridge
                {
                    let _ = b.start_bridge(&connection_id, false).await;
                }
            }
            ChannelPlatform::Discord => {
                self.discord
                    .update_routing(DiscordUpdateRoutingRequest {
                        connection_id: connection_id.clone(),
                        enabled,
                        auth_mode,
                        unlinked_runtime_mode_ceiling,
                        channel_scope,
                        allowed_scope_ids,
                        bot_bindings,
                    })
                    .map_err(map_discord_err)?;
            }
            ChannelPlatform::Telegram => {
                self.telegram
                    .update_routing(TelegramUpdateRoutingRequest {
                        connection_id: connection_id.clone(),
                        enabled,
                        auth_mode,
                        unlinked_runtime_mode_ceiling,
                        channel_scope,
                        allowed_scope_ids,
                        bot_bindings,
                    })
                    .map_err(map_telegram_err)?;
            }
        }
        if enabled == Some(false) {
            self.supervisor
                .stop_connection(platform, &connection_id)
                .await;
        } else if enabled == Some(true) {
            self.supervisor.sync_connection(platform, &connection_id);
        }
        self.get_connection(platform, &connection_id)
    }

    async fn test_ping(
        &self,
        plat: ChannelPlatform,
        cid: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let (ping, connection) = match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => self.ping_slack(cid).await?,
            ChannelPlatform::Discord => {
                self.discord.test_ping(cid).await.map_err(map_discord_err)?
            }
            ChannelPlatform::Telegram => self
                .telegram
                .test_ping(cid)
                .await
                .map_err(map_telegram_err)?,
        };
        Ok(BotChannelResult::Ping {
            ping,
            connection: Some(connection),
        })
    }

    async fn reconnect(
        &self,
        plat: ChannelPlatform,
        cid: &str,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let holder = self.holder(ctx);
        match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                let cfg = self
                    .slack
                    .get_connection(cid, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?
                    .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
                if !cfg.has_app_token {
                    if self.slack_oauth.load(cid).ok().flatten().is_none_or(|g| {
                        cfg.team_id.as_ref() != Some(&g.team_id) || g.bot_token.trim().is_empty()
                    }) {
                        return Err(UnifiedChannelError::NotAvailable(
                            "Re-authorize this Slack workspace in Settings > Channels > Slack."
                                .into(),
                        ));
                    }
                    self.slack
                        .update_routing(cid, Some(true), None, None, None, None, None, now_ms())
                        .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                } else if let Some(b) = &ctx.slack_bridge {
                    b.start_bridge(cid, true)
                        .await
                        .map_err(UnifiedChannelError::NotAvailable)?;
                } else {
                    self.slack
                        .reconnect_connection(cid, &holder, now_ms())
                        .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                }
            }
            ChannelPlatform::Discord => {
                self.supervisor.stop_connection(plat, cid).await;
                self.discord
                    .reconnect(cid, &self.holder_id, now_ms())
                    .map_err(map_discord_err)?;
            }
            ChannelPlatform::Telegram => {
                self.supervisor.stop_connection(plat, cid).await;
                self.telegram
                    .reconnect(cid, &self.holder_id, now_ms())
                    .map_err(map_telegram_err)?;
            }
        }
        self.supervisor.sync_connection(plat, cid);
        self.get_connection(plat, cid)
    }

    async fn disconnect(
        &self,
        plat: ChannelPlatform,
        cid: &str,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let (holder, active_seq) = (self.holder(ctx), self.supervisor.active_lease(plat, cid));
        self.supervisor.stop_connection(plat, cid).await;
        match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                if let Some(b) = &ctx.slack_bridge {
                    b.stop_bridge(cid, "disconnected").await;
                }
                self.slack
                    .update_routing(cid, Some(false), None, None, None, None, None, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                let _ = self.slack.stop_connection(cid, &holder, now_ms());
            }
            ChannelPlatform::Discord => {
                self.discord
                    .disconnect(cid, &self.holder_id, active_seq, now_ms())
                    .map_err(map_discord_err)?;
            }
            ChannelPlatform::Telegram => {
                self.telegram
                    .disconnect(cid, Some(&self.holder_id), active_seq, now_ms())
                    .map_err(map_telegram_err)?;
            }
        }
        self.supervisor.sync_bridge_runner();
        self.get_connection(plat, cid)
    }

    async fn remove_connection(
        &self,
        plat: ChannelPlatform,
        cid: &str,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let (holder, active_seq) = (self.holder(ctx), self.supervisor.active_lease(plat, cid));
        self.supervisor.stop_connection(plat, cid).await;
        let res = match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                let oauth = self.slack_oauth.load(cid).ok().flatten();
                if let Some(b) = &ctx.slack_bridge {
                    b.stop_bridge(cid, "connection removed").await;
                }
                let team = self
                    .slack
                    .remove_connection(cid, &holder, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                let _ = self.slack_oauth.remove(cid);
                let scope = team.or_else(|| oauth.as_ref().map(|b| b.team_id.clone()));
                let warn = match (oauth.is_some(), scope.as_deref()) {
                    (true, Some(s)) => self.try_unbind_scope(ctx, ChannelPlatform::Slack, s).await,
                    _ => None,
                };
                Ok(BotChannelResult::Removed {
                    connection_id: cid.to_owned(),
                    remote_revoke_warning: warn,
                })
            }
            ChannelPlatform::Discord => {
                let managed = self
                    .discord
                    .get_connection(cid)
                    .map_err(map_discord_err)?
                    .is_some_and(|(c, _)| c.mode == ChannelConnectionMode::OAuthManaged);
                let unbinder = BridgeUnbindAdapter {
                    bridge_http: self.bridge_http.clone(),
                    auth: self.resolve_bridge_auth(ctx),
                    managed,
                };
                let rem = self
                    .discord
                    .remove_connection_with_unbinder(cid, Some(&unbinder))
                    .await
                    .map_err(map_discord_err)?;
                Ok(BotChannelResult::Removed {
                    connection_id: rem.connection_id,
                    remote_revoke_warning: rem.remote_revoke_warning,
                })
            }
            ChannelPlatform::Telegram => {
                let managed = self
                    .telegram
                    .get_connection(cid)
                    .map_err(map_telegram_err)?
                    .is_some_and(|(c, _)| c.mode == ChannelConnectionMode::OAuthManaged);
                let (bridge, auth) = (self.bridge_http.clone(), self.resolve_bridge_auth(ctx));
                let rem = self
                    .telegram
                    .remove_connection(
                        cid,
                        Some(&self.holder_id),
                        active_seq,
                        now_ms(),
                        |_, chat_id| {
                            let scope = chat_id.map(str::to_owned);
                            async move {
                                if !managed {
                                    return Ok(());
                                }
                                let Some(scope) = scope else {
                                    return Ok(());
                                };
                                let Some((jwt, nid)) = auth else {
                                    return Err(
                                        "host entitlement unavailable for remote unbind".into()
                                    );
                                };
                                bridge
                                    .unbind_scope(&jwt, &nid, ChannelPlatform::Telegram, &scope)
                                    .await
                                    .map_err(|e| e.to_string())
                            }
                        },
                    )
                    .await
                    .map_err(map_telegram_err)?;
                Ok(BotChannelResult::Removed {
                    connection_id: rem.connection_id,
                    remote_revoke_warning: rem.remote_revoke_warning,
                })
            }
        };
        self.supervisor.sync_bridge_runner();
        res
    }

    fn issue_link_code(
        &self,
        plat: ChannelPlatform,
        cid: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let now = now_ms();
        let link_code = match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                let i = self
                    .slack
                    .issue_link_code(cid, SLACK_OWNER_ACCOUNT_ID, now, SLACK_LINK_CODE_TTL_MS)
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                ChannelLinkCodeView {
                    code: i.code,
                    expires_at: rfc3339(i.expires_at_ms),
                    deep_link_url: None,
                }
            }
            ChannelPlatform::Discord => self
                .discord
                .issue_link_code(cid, SLACK_OWNER_ACCOUNT_ID, now)
                .map_err(map_discord_err)?,
            ChannelPlatform::Telegram => self
                .telegram
                .issue_link_code(cid, SLACK_OWNER_ACCOUNT_ID, now)
                .map_err(map_telegram_err)?,
        };
        Ok(BotChannelResult::LinkCode { link_code })
    }

    fn unlink_user(
        &self,
        plat: ChannelPlatform,
        cid: &str,
        uid: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                let team = self
                    .slack
                    .get_connection(cid, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?
                    .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?
                    .team_id
                    .unwrap_or_default();
                self.slack
                    .unlink_user(cid, &team, uid)
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?;
            }
            ChannelPlatform::Discord => {
                self.discord
                    .unlink_user(cid, uid)
                    .map_err(map_discord_err)?;
            }
            ChannelPlatform::Telegram => {
                self.telegram
                    .unlink_user(cid, uid)
                    .map_err(map_telegram_err)?;
            }
        }
        self.get_connection(plat, cid)
    }

    async fn list_scopes(
        &self,
        plat: ChannelPlatform,
        cid: &str,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let scopes = match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                if let Some(b) = &ctx.slack_bridge {
                    b.list_channels(cid).await?
                } else {
                    let cfg = self
                        .slack
                        .get_connection(cid, now_ms())
                        .map_err(|e| map_slack_err(&self.slack, cid, e))?
                        .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
                    cfg.allowed_channel_ids
                        .into_iter()
                        .map(|id| ChannelScopeOption {
                            name: id.clone(),
                            id,
                            is_private: false,
                            is_member: true,
                            kind: Some("channel".into()),
                        })
                        .collect()
                }
            }
            ChannelPlatform::Discord => self
                .discord
                .list_scopes(cid)
                .await
                .map_err(map_discord_err)?,
            ChannelPlatform::Telegram => {
                self.telegram.list_scopes(cid).map_err(map_telegram_err)?
            }
        };
        Ok(BotChannelResult::Scopes { scopes })
    }

    fn slack_connection_with_links(
        &self,
        cid: &str,
    ) -> Result<(ChannelConnectionConfig, Vec<ChannelLinkedUserView>), UnifiedChannelError> {
        let cfg = self
            .slack
            .get_connection(cid, now_ms())
            .map_err(|e| map_slack_err(&self.slack, cid, e))?
            .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
        let links = self
            .slack
            .list_linked_users(cid)
            .map_err(|e| map_slack_err(&self.slack, cid, e))?
            .into_iter()
            .map(|u| ChannelLinkedUserView {
                external_user_id: u.slack_user_id,
                external_scope_id: Some(u.team_id),
                goat_account_id: u.goat_account_id,
                linked_at: rfc3339(u.linked_at_ms),
                display_name: None,
            })
            .collect();
        Ok((self.slack_to_unified(cfg), links))
    }

    pub(super) fn slack_to_unified(&self, cfg: SlackConnectionConfig) -> ChannelConnectionConfig {
        let oauth = self
            .slack_oauth
            .load(&cfg.connection_id)
            .ok()
            .flatten()
            .filter(|bundle| {
                !cfg.has_app_token
                    && bundle.connection_id == cfg.connection_id
                    && cfg.team_id.as_ref() == Some(&bundle.team_id)
            });
        let mut view = slack_to_unified_config(cfg, oauth.as_ref());
        if let Some(grant) = oauth.filter(|bundle| !bundle.scopes.is_empty()) {
            let mut report =
                goat2_contracts::SlackScopeReport::from_header(Some(&grant.scopes.join(",")));
            // Reauthorization can only add scopes requested by the managed app.
            report.missing_feature.retain(|scope| {
                !matches!(
                    scope.as_str(),
                    "assistant:write"
                        | "chat:write.customize"
                        | "chat:write.public"
                        | "mpim:write"
                        | "team:read"
                )
            });
            view.scope_report = Some(report);
        }
        if view.has_app_token
            && let Some(name) = self.slack.tool_team_name(&view.connection_id)
        {
            view.display_name = Some(name);
        }
        view
    }

    async fn try_unbind_scope(
        &self,
        ctx: &ChannelOpContext,
        plat: ChannelPlatform,
        scope: &str,
    ) -> Option<String> {
        let Some((jwt, nid)) = self.resolve_bridge_auth(ctx) else {
            return Some("Local connection removed, but host entitlement was unavailable to unbind remote bridge.".into());
        };
        self.bridge_http
            .unbind_scope(&jwt, &nid, plat, scope)
            .await
            .err()
            .map(|e| goat2_secret_redaction::redact_text(&e.to_string()))
    }

    fn resolve_bridge_auth(&self, ctx: &ChannelOpContext) -> Option<(String, String)> {
        if let (Some(jwt), Some(nid)) = (
            non_empty(ctx.entitlement_jwt.as_deref()),
            non_empty(ctx.node_id.as_deref()),
        ) {
            return Some((jwt.to_owned(), nid.to_owned()));
        }
        let creds = push_creds::load(&self.data_dir.join("pen"), None).ok()?;
        Some((creds.token, node_id(&creds.signer.public_key())))
    }

    fn require_bridge_auth(
        &self,
        ctx: &ChannelOpContext,
    ) -> Result<(String, String), UnifiedChannelError> {
        self.resolve_bridge_auth(ctx).ok_or_else(|| {
            UnifiedChannelError::NotAllowed(
                "Sign in to your GOAT account for 1-Click channel onboarding, or use BYOB mode."
                    .into(),
            )
        })
    }

    fn holder(&self, ctx: &ChannelOpContext) -> String {
        non_empty(ctx.holder_machine_id.as_deref())
            .map(str::to_owned)
            .unwrap_or_else(|| self.holder_id.clone())
    }
}

struct BridgeUnbindAdapter {
    bridge_http: BridgeHttpClient,
    auth: Option<(String, String)>,
    managed: bool,
}

#[async_trait]
impl DiscordBridgeUnbinder for BridgeUnbindAdapter {
    async fn unbind_guild(&self, _: &str, guild_id: &str) -> Result<(), String> {
        if !self.managed {
            return Ok(());
        }
        let Some((jwt, nid)) = self.auth.as_ref() else {
            return Err("host entitlement unavailable for remote unbind".into());
        };
        self.bridge_http
            .unbind_scope(jwt, nid, ChannelPlatform::Discord, guild_id)
            .await
            .map_err(|e| e.to_string())
    }
}

pub(super) fn make_ping(
    u: &ChannelConnectionConfig,
    ok: bool,
    ready: bool,
    status: ChannelConnectionStatus,
    message: String,
    started: Instant,
) -> ChannelPingView {
    ChannelPingView {
        ok,
        ready,
        status,
        message,
        external_scope_id: u.external_scope_id.clone(),
        display_name: u.display_name.clone(),
        bot_handle: u.bot_handle.clone(),
        latency_ms: Some(started.elapsed().as_millis() as u64),
    }
}

/// Legacy GOAT 1 mobile deep-link callback scheme kept accepted only for channel OAuth returns.
const LEGACY_DEEP_LINK_CALLBACK_SCHEME: &str = "goat";

fn normalize_deep_link_callback(url: &url::Url) -> Option<String> {
    let scheme = url.scheme();
    if scheme != LEGACY_DEEP_LINK_CALLBACK_SCHEME
        && !goat2_contracts::is_valid_mobile_oauth_scheme(scheme)
    {
        return None;
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let valid_path = match url.host_str() {
        Some("oauth") => matches!(url.path(), "/callback" | "/callback/"),
        None => matches!(url.path(), "" | "/"),
        _ => false,
    };
    valid_path.then(|| format!("{scheme}://oauth/callback"))
}

fn normalize_loopback_callback(url: &url::Url, base: Option<&str>) -> Option<String> {
    if url.scheme() != "http"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let port = url.port().filter(|&p| p >= 1024)?;
    if !matches!(url.path(), "" | "/" | CHANNEL_OAUTH_CALLBACK_PATH) {
        return None;
    }
    let host = match url.host()? {
        url::Host::Ipv4(ip) if ip == std::net::Ipv4Addr::LOCALHOST => "127.0.0.1",
        url::Host::Ipv6(ip) if ip == std::net::Ipv6Addr::LOCALHOST => "[::1]",
        url::Host::Domain(d) if d.eq_ignore_ascii_case("localhost") => {
            let base_is_v6 = base
                .and_then(|b| url::Url::parse(b.trim()).ok())
                .is_some_and(|b| {
                    b.port() == Some(port)
                        && matches!(b.host(), Some(url::Host::Ipv6(ip)) if ip == std::net::Ipv6Addr::LOCALHOST)
                });
            if base_is_v6 { "[::1]" } else { "127.0.0.1" }
        }
        _ => return None,
    };
    Some(format!("http://{host}:{port}{CHANNEL_OAUTH_CALLBACK_PATH}"))
}

fn normalize_callback_candidate(raw: &str, base: Option<&str>) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "manual" {
        return Some("manual".to_owned());
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    normalize_deep_link_callback(&parsed).or_else(|| normalize_loopback_callback(&parsed, base))
}

fn resolve_callback_target(
    platform: ChannelPlatform,
    cb: Option<&str>,
    base: Option<&str>,
) -> String {
    if platform == ChannelPlatform::Telegram {
        return "manual".into();
    }
    if let Some(raw) = non_empty(cb) {
        if let Some(target) = normalize_callback_candidate(raw, base) {
            return target;
        }
        if is_remote_web_origin(raw) {
            return "manual".into();
        }
    }
    if let Some(target) = non_empty(base)
        .and_then(|raw| url::Url::parse(raw).ok())
        .and_then(|parsed| normalize_loopback_callback(&parsed, None))
    {
        return target;
    }
    "manual".into()
}

/// A page on a non-loopback http(s) origin (hosted web, a LAN or tailnet address) may run on another device,
/// where this host's loopback callback is unreachable (#5552): such a client gets the bridge's manual page.
fn is_remote_web_origin(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    match url.host() {
        Some(url::Host::Ipv4(ip)) => !ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => {
            !(ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()))
        }
        Some(url::Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            !(d == "localhost" || d.ends_with(".localhost"))
        }
        None => false,
    }
}

/// The platform a connection op names (`list_connections` may name any platform, sidecar included:
/// a sidecar has no connections, so it lists none).
fn op_platform(op: &BotChannelOp) -> Option<ChannelPlatform> {
    use BotChannelOp::*;
    match op {
        ListConnections { .. }
        | ListSidecarSlots
        | UpsertSidecarSlot { .. }
        | ReconnectSidecarSlot { .. }
        | StopAndRestartSidecarSlot { .. }
        | RemoveSidecarSlot { .. } => None,
        GetConnection { platform, .. }
        | StartOAuth { platform, .. }
        | CompleteOAuth { platform, .. }
        | ConfigureByob { platform, .. }
        | UpdateRouting { platform, .. }
        | TestPing { platform, .. }
        | Reconnect { platform, .. }
        | Disconnect { platform, .. }
        | RemoveConnection { platform, .. }
        | IssueLinkCode { platform, .. }
        | UnlinkUser { platform, .. }
        | ListScopes { platform, .. } => Some(*platform),
    }
}

/// A connection op that names the sidecar platform: sidecar slots have their own ops.
fn sidecar_connection_op_error() -> UnifiedChannelError {
    UnifiedChannelError::InvalidRequest(
        "Sidecar slots have no connections; use the sidecar slot operations".into(),
    )
}

fn default_oauth_hint(p: ChannelPlatform) -> &'static str {
    match p {
        ChannelPlatform::Sidecar => "sidecar",
        ChannelPlatform::Slack => "slack-oauth",
        ChannelPlatform::Discord => "discord-oauth",
        ChannelPlatform::Telegram => "telegram-managed",
    }
}
fn format_callback_label(c: &ChannelConnectionConfig) -> String {
    let p = match c.platform {
        ChannelPlatform::Sidecar => "Sidecar",
        ChannelPlatform::Slack => "Slack",
        ChannelPlatform::Discord => "Discord",
        ChannelPlatform::Telegram => "Telegram",
    };
    let t = c
        .display_name
        .as_deref()
        .or(c.external_scope_id.as_deref())
        .unwrap_or(&c.connection_id);
    format!("{p} ({t})")
}
fn choose_oauth_conn_id(pending: &str, remote: &str, hint: &str, fallback: &str) -> String {
    if !pending.is_empty() {
        pending.to_owned()
    } else if !remote.is_empty() && remote != hint {
        remote.to_owned()
    } else {
        fallback.to_owned()
    }
}
fn non_empty(v: Option<&str>) -> Option<&str> {
    v.map(str::trim).filter(|s| !s.is_empty())
}

fn auto_link_slack_oauth_installer(
    slack: &SlackChannelManager,
    connection_id: &str,
    team_id: &str,
    bot_user_id: Option<&str>,
    authed_user_id: Option<&str>,
    now_ms: u64,
) -> Result<(), SlackManagerError> {
    let Some(raw_uid) = authed_user_id else {
        return Ok(());
    };
    let uid = raw_uid.trim();
    let bot_match = bot_user_id.map(str::trim) == Some(uid);
    let valid_user = is_slack_id(uid) && uid.starts_with(['U', 'W']);
    if !valid_user || bot_match {
        tracing::warn!(
            connection_id = %connection_id,
            team_id = %team_id,
            valid_user,
            bot_match,
            "skipping Slack OAuth installer auto-link: invalid or bot user ID"
        );
        return Ok(());
    }
    if slack
        .auth()
        .lookup_linked_account(connection_id, team_id, uid)?
        .is_none()
    {
        if !slack.auth().link_user_with_ceiling(
            connection_id,
            team_id,
            uid,
            SLACK_OWNER_ACCOUNT_ID,
            RuntimeMode::FullAccess,
            now_ms,
        )? {
            return Ok(());
        }
        tracing::info!(
            connection_id = %connection_id,
            team_id = %team_id,
            slack_user_id = %uid,
            "auto-linked installing Slack user on OAuth completion"
        );
    }
    Ok(())
}

fn map_bridge_err(err: BridgeError) -> UnifiedChannelError {
    use BridgeError::*;
    match err {
        OAuthStateNotFound | OAuthStateExpired | OAuthPlatformMismatch => {
            UnifiedChannelError::InvalidState
        }
        InvalidRequest(m) | InvalidConfig(m) => UnifiedChannelError::InvalidRequest(m),
        Storage(m) => UnifiedChannelError::Internal(m),
        other => UnifiedChannelError::Upstream(other.to_string()),
    }
}
pub(super) fn map_slack_err(
    slack: &SlackChannelManager,
    cid: &str,
    err: SlackManagerError,
) -> UnifiedChannelError {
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
