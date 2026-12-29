//! Unified multi-platform bot channel orchestration (Slack multi-workspace OAuth v2 + Socket Mode
//! BYOB, Discord Managed OAuth2 + BYOB, Telegram 1-Click Deep-Link + BYOB).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    BotChannelOp, BotChannelResult, ChannelConnectionStatus, ChannelPlatform, ChannelScopeOption,
};

use crate::bridge_client::{
    BridgeClientConfig, BridgeHttpClient, DEFAULT_CHANNELS_BRIDGE_URL, PendingChannelOAuthStore,
};
use crate::discord::{DiscordChannelManager, DiscordRestClient, InMemoryDiscordLeaseBackend};
use crate::sidecar_bridge::{SidecarAppEventSink, SidecarBridge};
use crate::slack::SlackChannelManager;
use crate::slack::lease::InMemoryControlLeaseBackend;
use crate::slack_native::web_api::SLACK_API_BASE_URL;
use crate::slack_oauth::SlackOAuthTokenStore;
use crate::telegram::TelegramChannelManager;
use crate::unified_runtime::{UnifiedChannelInboundSink, UnifiedChannelSupervisor};
// Kept at this path: the channel modules and their tests read the clock as `crate::unified_manager::now_ms`.
pub(super) use crate::util::now_ms;

mod connections;
mod helpers;
mod oauth;
#[path = "unified_manager_slack.rs"]
mod slack_ping;
#[cfg(test)]
use {
    crate::bridge_client::BridgeError, crate::discord::DiscordCompleteOAuthRequest,
    crate::telegram::TelegramCompleteDeeplinkRequest, goat2_contracts::BotId,
};
#[cfg(test)]
#[path = "unified_manager_tests.rs"]
mod tests;

use helpers::{make_ping, map_slack_err, op_platform, sidecar_connection_op_error};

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
}
