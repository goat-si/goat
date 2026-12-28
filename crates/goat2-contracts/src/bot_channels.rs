//! Unified multi-platform bot channel wire and persistence contracts (Slack, Discord, Telegram,
//! and loopback sidecar slots).
//!
//! Credentials (`app_token`, `bot_token`, `user_token`, `signing_secret`, `public_key`) and OAuth
//! `handoff_code` values are write-only and never appear in [`ChannelConnectionConfig`] or any
//! [`BotChannelResult`]; responses expose only boolean presence flags.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::BotId;
use crate::model::RuntimeMode;
use crate::secret::SecretPlaintext;
use crate::sidecar::{SIDECAR_CONVERSATION_THREAD_PREFIX, SidecarSlotInput, SidecarSlotView};

/// Maximum number of channel-to-bot bindings permitted on one connection.
pub const BOT_CHANNEL_BINDING_LIMIT: usize = 100;

/// Thread ID prefix for Discord channel conversations.
pub const DISCORD_CONVERSATION_THREAD_PREFIX: &str = "thr_discord_";
/// Thread ID prefix for Telegram channel conversations.
pub const TELEGRAM_CONVERSATION_THREAD_PREFIX: &str = "thr_telegram_";

/// Thread ID prefix for unlinked Slack senders (must stay isolated).
pub const SLACK_UNLINKED_THREAD_PREFIX: &str = "thr_slack_unlinked_";
/// Thread ID prefix for unlinked Discord senders (must stay isolated).
pub const DISCORD_UNLINKED_THREAD_PREFIX: &str = "thr_discord_unlinked_";
/// Thread ID prefix for unlinked Telegram senders (must stay isolated).
pub const TELEGRAM_UNLINKED_THREAD_PREFIX: &str = "thr_telegram_unlinked_";

/// Whether a thread answers an unlinked conversation, or any Discord, Telegram or sidecar
/// conversation: one such thread serves every sender of its conversation, so its prefix proves no
/// identity.
pub fn is_untrusted_channel_thread_id(id: &str) -> bool {
    is_unlinked_external_channel_thread_id(id)
        || id.starts_with(DISCORD_CONVERSATION_THREAD_PREFIX)
        || id.starts_with(TELEGRAM_CONVERSATION_THREAD_PREFIX)
        || id.starts_with(SIDECAR_CONVERSATION_THREAD_PREFIX)
}

/// Returns `true` when `thread_id` belongs to an external bot-channel conversation
/// (Slack, Discord, Telegram, or a sidecar slot).
pub fn is_external_channel_thread_id(thread_id: &str) -> bool {
    thread_id.starts_with(crate::SLACK_CONVERSATION_THREAD_PREFIX)
        || thread_id.starts_with(DISCORD_CONVERSATION_THREAD_PREFIX)
        || thread_id.starts_with(TELEGRAM_CONVERSATION_THREAD_PREFIX)
        || thread_id.starts_with(SIDECAR_CONVERSATION_THREAD_PREFIX)
}

/// Returns `true` when `thread_id` is explicitly marked as an unlinked external-channel sender.
pub fn is_unlinked_external_channel_thread_id(thread_id: &str) -> bool {
    thread_id.starts_with(SLACK_UNLINKED_THREAD_PREFIX)
        || thread_id.starts_with(DISCORD_UNLINKED_THREAD_PREFIX)
        || thread_id.starts_with(TELEGRAM_UNLINKED_THREAD_PREFIX)
}

/// Supported external messaging platforms for GOAT Bot channels. `Sidecar` names a loopback
/// HTTP+SSE sidecar slot; it owns no connection and is managed with the `*_sidecar_slot` ops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ChannelPlatform {
    Slack,
    Discord,
    Telegram,
    Sidecar,
}

/// How a bot channel connection authenticates with its upstream platform.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ChannelConnectionMode {
    /// 1-click GOAT-managed OAuth / Deep-Link onboarding via the zero-egress bridge.
    #[serde(rename = "oauthManaged")]
    OAuthManaged,
    /// Bring-your-own-bot credentials stored locally on the host.
    #[default]
    Byob,
}

/// Runtime lifecycle status of a multi-platform bot channel connection.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ChannelConnectionStatus {
    #[default]
    Disabled,
    Connecting,
    Connected,
    Reconnecting,
    Error,
}

/// Identity authorization policy for inbound external channel messages.
///
/// Defaults to [`ChannelAuthMode::Linked`] so unlinked external senders are denied unless an owner
/// explicitly opts into [`ChannelAuthMode::Workspace`].
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ChannelAuthMode {
    #[default]
    Linked,
    Workspace,
}

/// Which channels/guilds/chats a connection accepts inbound messages from.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ChannelScope {
    #[default]
    All,
    Listed,
}

/// Maps an external scope (channel ID, guild ID, or chat ID) to a specific GOAT bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelBotBinding {
    pub scope_id: String,
    pub bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
}

/// Honest per-mode direct file transfer capabilities (0 B bridge egress invariant).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelAttachmentCapability {
    pub inbound_direct: bool,
    pub outbound_direct: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
}

/// Non-secret configuration and status snapshot for a multi-platform bot channel connection.
///
/// Write-only credentials never appear in this struct; only boolean presence flags are exposed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelConnectionConfig {
    pub connection_id: String,
    pub platform: ChannelPlatform,
    #[serde(default)]
    pub mode: ChannelConnectionMode,
    pub enabled: bool,
    #[serde(default)]
    pub status: ChannelConnectionStatus,
    /// Number of reconnect attempts observed for this connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reconnect_attempts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    /// Provider-verified scope identifier (`team_id` for Slack, `guild_id` for Discord, `chat_id` for Telegram).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub external_scope_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_handle: Option<String>,
    #[serde(default)]
    pub has_app_token: bool,
    #[serde(default)]
    pub has_bot_token: bool,
    #[serde(default)]
    pub has_user_token: bool,
    #[serde(default)]
    pub has_signing_secret: bool,
    #[serde(default)]
    pub has_public_key: bool,
    #[serde(default)]
    pub auth_mode: ChannelAuthMode,
    #[serde(default = "crate::slack::default_unlinked_runtime_mode_ceiling")]
    pub unlinked_runtime_mode_ceiling: RuntimeMode,
    #[serde(default)]
    pub channel_scope: ChannelScope,
    #[serde(default)]
    pub allowed_scope_ids: Vec<String>,
    #[serde(default)]
    pub bot_bindings: Vec<ChannelBotBinding>,
    #[serde(default)]
    pub attachment_capability: ChannelAttachmentCapability,
    /// Redacted error summary; never contains raw credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_error: Option<String>,
    /// Non-fatal warning when local removal succeeded but upstream/bridge unbind failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remote_revoke_warning: Option<String>,
    /// The saved Slack tool permissions. Other platforms and older hosts omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub slack_tool_opt_ins: Option<crate::SlackToolOptIns>,
    /// Slack only: the bot token's scopes against what GOAT uses ([crate::SlackScopeReport]);
    /// absent while unknown and on other platforms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scope_report: Option<crate::SlackScopeReport>,
}

/// Write-only credentials for BYOB channel configuration. Never returned in any host frame.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelCredentialsInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app_token: Option<SecretPlaintext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_token: Option<SecretPlaintext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_token: Option<SecretPlaintext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub signing_secret: Option<SecretPlaintext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub public_key: Option<SecretPlaintext>,
    #[serde(default)]
    pub clear_credentials: bool,
}

/// An external channel user linked to a GOAT account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelLinkedUserView {
    pub external_user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub external_scope_id: Option<String>,
    pub goat_account_id: String,
    /// RFC 3339 UTC timestamp.
    pub linked_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
}

/// One-time verification code for linking an external channel user to a GOAT account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelLinkCodeView {
    pub code: String,
    /// RFC 3339 UTC timestamp.
    pub expires_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deep_link_url: Option<String>,
}

/// One selectable external scope (Slack channel, Discord guild/channel, or Telegram chat/topic).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelScopeOption {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub is_private: bool,
    #[serde(default)]
    pub is_member: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kind: Option<String>,
}

/// Result of a `test_ping` op. Never carries credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelPingView {
    pub ok: bool,
    pub ready: bool,
    pub status: ChannelConnectionStatus,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub external_scope_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_handle: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub latency_ms: Option<u64>,
}

/// Answer to `start_oauth`: browser/deep-link URL plus transaction state and expiry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelOAuthStartResult {
    pub authorize_url: String,
    pub state: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub expires_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deep_link_bot_handle: Option<String>,
    #[serde(default)]
    pub manual_handoff_supported: bool,
}

/// Input payload for completing an OAuth / Deep-Link onboarding transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelOAuthCompleteInput {
    pub state: String,
    pub handoff_code: SecretPlaintext,
}

/// Unified bot channel operation carried by `ClientFrame::BotChannel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum BotChannelOp {
    ListConnections {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        platform: Option<ChannelPlatform>,
    },
    GetConnection {
        platform: ChannelPlatform,
        connection_id: String,
    },
    #[serde(rename = "start_oauth")]
    StartOAuth {
        platform: ChannelPlatform,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        connection_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        target_bot_id: Option<BotId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        callback_origin: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        client_surface: Option<String>,
    },
    #[serde(rename = "complete_oauth")]
    CompleteOAuth {
        platform: ChannelPlatform,
        state: String,
        handoff_code: SecretPlaintext,
    },
    ConfigureByob {
        platform: ChannelPlatform,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        connection_id: Option<String>,
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        auth_mode: Option<ChannelAuthMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        unlinked_runtime_mode_ceiling: Option<RuntimeMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        channel_scope: Option<ChannelScope>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        allowed_scope_ids: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        bot_bindings: Option<Vec<ChannelBotBinding>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        credentials: Option<ChannelCredentialsInput>,
    },
    UpdateRouting {
        platform: ChannelPlatform,
        connection_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        auth_mode: Option<ChannelAuthMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        unlinked_runtime_mode_ceiling: Option<RuntimeMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        channel_scope: Option<ChannelScope>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        allowed_scope_ids: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        bot_bindings: Option<Vec<ChannelBotBinding>>,
    },
    TestPing {
        platform: ChannelPlatform,
        connection_id: String,
    },
    Reconnect {
        platform: ChannelPlatform,
        connection_id: String,
    },
    Disconnect {
        platform: ChannelPlatform,
        connection_id: String,
    },
    RemoveConnection {
        platform: ChannelPlatform,
        connection_id: String,
    },
    IssueLinkCode {
        platform: ChannelPlatform,
        connection_id: String,
    },
    UnlinkUser {
        platform: ChannelPlatform,
        connection_id: String,
        external_user_id: String,
    },
    ListScopes {
        platform: ChannelPlatform,
        connection_id: String,
    },
    /// Lists the loopback sidecar slots with their saved settings and live status.
    ListSidecarSlots,
    /// Creates or updates one sidecar slot. Carries the write-only bearer token, so it stays local.
    UpsertSidecarSlot { slot: SidecarSlotInput },
    /// Reopens the slot's event stream without telling the sidecar to shut down.
    ReconnectSidecarSlot { slot_id: String },
    /// Sends `POST /shutdown` to the sidecar, then starts the slot again.
    StopAndRestartSidecarSlot { slot_id: String },
    /// Stops the slot (`POST /shutdown`), deletes its settings and its bearer token.
    RemoveSidecarSlot { slot_id: String },
}

/// Unified bot channel result returned in `CommandValue.bot_channel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BotChannelResult {
    Connections {
        connections: Vec<ChannelConnectionConfig>,
    },
    Connection {
        connection: ChannelConnectionConfig,
        #[serde(default)]
        linked_users: Vec<ChannelLinkedUserView>,
    },
    #[serde(rename = "oauth_start")]
    OAuthStart {
        oauth_start: ChannelOAuthStartResult,
    },
    Ping {
        ping: ChannelPingView,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        connection: Option<ChannelConnectionConfig>,
    },
    LinkCode {
        link_code: ChannelLinkCodeView,
    },
    Scopes {
        scopes: Vec<ChannelScopeOption>,
    },
    Removed {
        connection_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        remote_revoke_warning: Option<String>,
    },
    SidecarSlots {
        slots: Vec<SidecarSlotView>,
    },
    SidecarSlot {
        slot: SidecarSlotView,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::InputSource;
    use serde_json::json;

    #[test]
    fn channel_connection_config_defaults_and_omits_secrets() {
        let raw = json!({
            "connectionId": "discord-1",
            "platform": "discord",
            "enabled": true,
            "hasBotToken": true
        });
        let cfg: ChannelConnectionConfig = serde_json::from_value(raw).unwrap();
        assert_eq!(cfg.platform, ChannelPlatform::Discord);
        assert_eq!(cfg.mode, ChannelConnectionMode::Byob);
        assert_eq!(cfg.auth_mode, ChannelAuthMode::Linked);
        assert_eq!(
            cfg.unlinked_runtime_mode_ceiling,
            RuntimeMode::ApprovalRequired
        );
        assert_eq!(cfg.channel_scope, ChannelScope::All);
        assert_eq!(cfg.status, ChannelConnectionStatus::Disabled);

        let encoded = serde_json::to_value(&cfg).unwrap();
        let obj = encoded.as_object().unwrap();
        assert!(!obj.contains_key("botToken"));
        assert!(!obj.contains_key("appToken"));
        assert!(!obj.contains_key("userToken"));
        assert!(!obj.contains_key("signingSecret"));
        assert!(!obj.contains_key("publicKey"));
    }

    #[test]
    fn bot_channel_op_and_result_roundtrip() {
        let ops = [
            BotChannelOp::ListConnections {
                platform: Some(ChannelPlatform::Telegram),
            },
            BotChannelOp::StartOAuth {
                platform: ChannelPlatform::Discord,
                connection_id: None,
                target_bot_id: Some(BotId::new("goat")),
                callback_origin: Some("http://127.0.0.1:4242".into()),
                client_surface: Some("desktop".into()),
            },
            BotChannelOp::CompleteOAuth {
                platform: ChannelPlatform::Slack,
                state: "state-1".into(),
                handoff_code: SecretPlaintext::new("handoff-secret"),
            },
            BotChannelOp::ConfigureByob {
                platform: ChannelPlatform::Telegram,
                connection_id: Some("tg-1".into()),
                enabled: true,
                auth_mode: Some(ChannelAuthMode::Linked),
                unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
                channel_scope: Some(ChannelScope::Listed),
                allowed_scope_ids: Some(vec!["12345".into()]),
                bot_bindings: None,
                credentials: Some(ChannelCredentialsInput {
                    bot_token: Some(SecretPlaintext::new("123:ABC")),
                    ..Default::default()
                }),
            },
            BotChannelOp::RemoveConnection {
                platform: ChannelPlatform::Slack,
                connection_id: "slack-1".into(),
            },
        ];
        for op in ops {
            let encoded = serde_json::to_value(&op).unwrap();
            let decoded: BotChannelOp = serde_json::from_value(encoded).unwrap();
            assert_eq!(decoded, op);
        }

        let start = serde_json::to_value(BotChannelResult::OAuthStart {
            oauth_start: ChannelOAuthStartResult {
                authorize_url: "https://channels.trygoat.ai/v1/oauth".into(),
                state: "st".into(),
                expires_at_ms: 1_700_000_000_000,
                deep_link_bot_handle: Some("GoatBot".into()),
                manual_handoff_supported: true,
            },
        })
        .unwrap();
        assert_eq!(start["kind"], json!("oauth_start"));
        assert!(start["oauthStart"].is_object());

        let removed = serde_json::to_value(BotChannelResult::Removed {
            connection_id: "conn-1".into(),
            remote_revoke_warning: Some("offline".into()),
        })
        .unwrap();
        assert_eq!(removed["kind"], json!("removed"));
        assert_eq!(removed["connectionId"], json!("conn-1"));
        assert_eq!(removed["remoteRevokeWarning"], json!("offline"));
    }

    #[test]
    fn sidecar_bot_channel_ops_and_results_roundtrip_wire_names() {
        let slot = SidecarSlotInput {
            slot_id: "relay-1".into(),
            display_name: "Relay".into(),
            base_url: "http://127.0.0.1:4100".into(),
            enabled: true,
            target_bot_id: None,
            effective_runtime_mode: Some(RuntimeMode::ApprovalRequired),
            allowed_sender_ids: Some(vec!["sender-1".into()]),
            open_dm: Some(false),
            allow_attachments: Some(false),
            backpressure_policy: Some(crate::SidecarBackpressurePolicy::DropNewest),
            events_path: None,
            health_path: None,
            outbound_path: None,
            shutdown_path: None,
            bearer_token: Some(SecretPlaintext::new("sidecar-test-token")),
        };
        let ops = [
            (BotChannelOp::ListSidecarSlots, "list_sidecar_slots"),
            (
                BotChannelOp::UpsertSidecarSlot { slot },
                "upsert_sidecar_slot",
            ),
            (
                BotChannelOp::ReconnectSidecarSlot {
                    slot_id: "relay-1".into(),
                },
                "reconnect_sidecar_slot",
            ),
            (
                BotChannelOp::StopAndRestartSidecarSlot {
                    slot_id: "relay-1".into(),
                },
                "stop_and_restart_sidecar_slot",
            ),
            (
                BotChannelOp::RemoveSidecarSlot {
                    slot_id: "relay-1".into(),
                },
                "remove_sidecar_slot",
            ),
        ];
        for (op, wire_name) in ops {
            let encoded = serde_json::to_value(&op).unwrap();
            assert_eq!(encoded["op"], json!(wire_name));
            if matches!(op, BotChannelOp::UpsertSidecarSlot { .. }) {
                assert_eq!(encoded["slot"]["slotId"], json!("relay-1"));
                assert_eq!(encoded["slot"]["bearerToken"], json!("sidecar-test-token"));
                assert!(encoded["slot"].get("slot_id").is_none());
            } else if !matches!(op, BotChannelOp::ListSidecarSlots) {
                assert_eq!(encoded["slotId"], json!("relay-1"));
            }
            let decoded: BotChannelOp = serde_json::from_value(encoded).unwrap();
            assert_eq!(decoded, op);
        }

        let view = SidecarSlotView {
            settings: crate::SidecarSlotSettings {
                slot_id: "relay-1".into(),
                display_name: "Relay".into(),
                base_url: "http://127.0.0.1:4100".into(),
                enabled: true,
                target_bot_id: None,
                effective_runtime_mode: RuntimeMode::ApprovalRequired,
                allowed_sender_ids: Vec::new(),
                open_dm: false,
                allow_attachments: false,
                backpressure_policy: crate::SidecarBackpressurePolicy::DropNewest,
                has_bearer_token: true,
                events_path: None,
                health_path: None,
                outbound_path: None,
                shutdown_path: None,
            },
            summary: None,
            pending_inbound: 0,
            last_receipt: None,
            owner_alert: Some("The sidecar refused the bearer token (HTTP 401).".into()),
        };
        let results = [
            (
                BotChannelResult::SidecarSlots {
                    slots: vec![view.clone()],
                },
                "sidecar_slots",
            ),
            (BotChannelResult::SidecarSlot { slot: view }, "sidecar_slot"),
        ];
        for (result, wire_name) in results {
            let encoded = serde_json::to_value(&result).unwrap();
            assert_eq!(encoded["kind"], json!(wire_name));
            if matches!(result, BotChannelResult::SidecarSlots { .. }) {
                assert_eq!(encoded["slots"][0]["settings"]["slotId"], json!("relay-1"));
                assert_eq!(
                    encoded["slots"][0]["ownerAlert"],
                    json!("The sidecar refused the bearer token (HTTP 401).")
                );
            } else {
                assert_eq!(encoded["slot"]["settings"]["slotId"], json!("relay-1"));
            }
            let decoded: BotChannelResult = serde_json::from_value(encoded).unwrap();
            assert_eq!(decoded, result);
        }
    }

    #[test]
    fn input_source_external_channels_roundtrip_and_are_human() {
        let discord = InputSource::Discord {
            connection_id: "disc-1".into(),
            guild_id: Some("g1".into()),
            guild_name: Some("GOAT HQ".into()),
            channel_id: "c1".into(),
            channel_name: Some("general".into()),
            thread_id: Some("th1".into()),
            user_id: "u1".into(),
            user_name: Some("alice".into()),
            is_direct_message: Some(false),
            message_id: "m1".into(),
        };
        let telegram = InputSource::Telegram {
            connection_id: "tg-1".into(),
            chat_id: "-100123".into(),
            chat_title: Some("Ops".into()),
            message_thread_id: Some("42".into()),
            user_id: "99".into(),
            user_name: Some("bob".into()),
            is_direct_message: Some(false),
            message_id: "55".into(),
        };
        let sidecar = InputSource::Sidecar {
            slot_id: "relay-1".into(),
            slot_name: Some("WA Relay".into()),
            platform_name: Some("WhatsApp".into()),
            sender_id: "sender-1".into(),
            sender_name: Some("Carol".into()),
            conversation_id: Some("conversation-1".into()),
            room_name: Some("Team".into()),
            is_direct_message: Some(false),
            event_key: "event-1".into(),
        };
        assert!(discord.is_human());
        assert!(telegram.is_human());
        assert!(sidecar.is_human());
        for src in [discord, telegram, sidecar] {
            let encoded = serde_json::to_value(&src).unwrap();
            if matches!(src, InputSource::Sidecar { .. }) {
                assert_eq!(encoded["kind"], json!("sidecar"));
                assert_eq!(encoded["slotId"], json!("relay-1"));
                assert_eq!(encoded["slotName"], json!("WA Relay"));
                assert_eq!(encoded["platformName"], json!("WhatsApp"));
                assert_eq!(encoded["senderId"], json!("sender-1"));
                assert_eq!(encoded["senderName"], json!("Carol"));
                assert_eq!(encoded["conversationId"], json!("conversation-1"));
                assert_eq!(encoded["roomName"], json!("Team"));
                assert_eq!(encoded["isDirectMessage"], json!(false));
                assert_eq!(encoded["eventKey"], json!("event-1"));
            }
            let decoded: InputSource = serde_json::from_value(encoded).unwrap();
            assert_eq!(decoded, src);
        }

        // Legacy logs without optional provenance fields decode cleanly.
        for legacy_json in [
            json!({"kind":"discord","connectionId":"disc-1","channelId":"c1","userId":"u1","messageId":"m1"}),
            json!({"kind":"telegram","connectionId":"tg-1","chatId":"-100123","userId":"99","messageId":"55"}),
            json!({"kind":"sidecar","slotId":"relay-1","senderId":"sender-1","eventKey":"event-1"}),
        ] {
            let decoded: InputSource = serde_json::from_value(legacy_json).unwrap();
            assert!(decoded.is_human());
        }
    }

    #[test]
    fn external_channel_thread_id_predicates_cover_all_platforms() {
        assert!(is_external_channel_thread_id("thr_slack_1"));
        assert!(is_external_channel_thread_id("thr_discord_1"));
        assert!(is_external_channel_thread_id("thr_telegram_1"));
        assert!(is_external_channel_thread_id("thr_sidecar_relay_1"));
        assert!(is_untrusted_channel_thread_id("thr_sidecar_relay_1"));
        assert!(!is_external_channel_thread_id("thr_worker_1"));
        assert!(!is_untrusted_channel_thread_id("thr_worker_1"));

        assert!(is_unlinked_external_channel_thread_id(
            "thr_slack_unlinked_1"
        ));
        assert!(is_unlinked_external_channel_thread_id(
            "thr_discord_unlinked_1"
        ));
        assert!(is_unlinked_external_channel_thread_id(
            "thr_telegram_unlinked_1"
        ));
        assert!(!is_unlinked_external_channel_thread_id("thr_discord_1"));
    }
}
