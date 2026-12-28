//! Slack channel wire and persistence contracts.
//!
//! Credentials (app token, bot token, signing secret) are write-only and never appear in
//! [`SlackConnectionConfig`]; responses expose only boolean presence flags.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::BotId;
use crate::model::RuntimeMode;

/// Maximum number of Slack channel-to-bot bindings permitted on one connection.
pub const SLACK_BOT_BINDING_LIMIT: usize = 100;

/// Identity authorization policy for inbound Slack messages.
///
/// Defaults to [`SlackAuthMode::Linked`] so unlinked Slack users are denied unless a workspace
/// owner explicitly opts into [`SlackAuthMode::Workspace`].
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum SlackAuthMode {
    /// Only Slack users whose account has been linked to GOAT may start or continue work.
    #[default]
    Linked,
    /// Any user in the connected Slack workspace may start work up to
    /// `unlinkedRuntimeModeCeiling`.
    Workspace,
}

/// Which channels a Slack connection accepts inbound messages from.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum SlackChannelScope {
    /// Every channel the Slack bot is a member of.
    #[default]
    All,
    /// Only channel IDs explicitly listed in `allowedChannelIds`.
    Listed,
}

impl SlackChannelScope {
    /// Resolves an optional scope field: an explicit value wins, otherwise a non-empty allowlist
    /// implies [`SlackChannelScope::Listed`] and an empty one implies [`SlackChannelScope::All`].
    pub fn resolve(scope: Option<Self>, allowed_channel_ids: &[String]) -> Self {
        match scope {
            Some(explicit) => explicit,
            None if !allowed_channel_ids.is_empty() => Self::Listed,
            None => Self::All,
        }
    }
}

/// Runtime lifecycle status of a Slack Socket Mode connection.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum SlackConnectionStatus {
    #[default]
    Disabled,
    Connecting,
    Connected,
    Reconnecting,
    Error,
}

/// Maps a Slack channel ID to a specific GOAT bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackBotBinding {
    pub channel_id: String,
    pub bot_id: BotId,
}

/// Most recent outbound Slack delivery failure (without secrets or raw Slack payloads).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackDeliveryError {
    pub code: String,
    /// RFC 3339 UTC timestamp.
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub channel_id: Option<String>,
}

/// Destination address for replying back to a Slack channel or thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReplyAddress {
    pub channel_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_ts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team_id: Option<String>,
    #[serde(default)]
    pub reply_broadcast: bool,
}

/// Control-plane Socket Mode ownership lease for a Slack connection (`slack.socket/<connectionId>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackLeaseState {
    pub connection_id: String,
    /// Canonical control lease key: `slack.socket/<connectionId>`.
    pub lease_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub holder_machine_id: Option<String>,
    /// Strictly monotonic fencing token issued by the control record.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub lease_seq: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub acquired_at_ms: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub expires_at_ms: Option<u64>,
    pub active: bool,
}

/// Default ceiling for unlinked workspace users when [`SlackAuthMode::Workspace`] is enabled.
/// Stays `approval-required`: the capability fence keeps an unlinked sender out of personal data,
/// but not out of the engine's shell and files, so full access for anyone in the workspace is
/// the person's explicit choice per connection, never a default.
pub fn default_unlinked_runtime_mode_ceiling() -> RuntimeMode {
    RuntimeMode::ApprovalRequired
}

/// Public configuration and status snapshot for a Slack connection.
///
/// Tokens are write-only and never included in this struct.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackConnectionConfig {
    pub connection_id: String,
    pub enabled: bool,
    pub has_app_token: bool,
    pub has_bot_token: bool,
    pub has_signing_secret: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_user_id: Option<String>,
    #[serde(default)]
    pub auth_mode: SlackAuthMode,
    #[serde(default = "default_unlinked_runtime_mode_ceiling")]
    pub unlinked_runtime_mode_ceiling: RuntimeMode,
    #[serde(default)]
    pub channel_scope: SlackChannelScope,
    #[serde(default)]
    pub allowed_channel_ids: Vec<String>,
    #[serde(default)]
    pub bot_bindings: Vec<SlackBotBinding>,
    #[serde(default)]
    pub status: SlackConnectionStatus,
    /// Redacted error summary; never contains raw credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_delivery_error: Option<SlackDeliveryError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lease: Option<SlackLeaseState>,
    /// Slack tools turned on beyond the connected defaults ([crate::SlackToolOptIns]).
    #[serde(default)]
    #[ts(optional, as = "Option<crate::SlackToolOptIns>")]
    pub tool_opt_ins: crate::SlackToolOptIns,
    /// A user token (`xoxp-`) for the search opt-in is saved (write-only, never returned).
    #[serde(default)]
    #[ts(optional, as = "Option<bool>")]
    pub has_user_token: bool,
    /// The bot token's scopes against what GOAT uses, from the last Slack answer of the running
    /// connection; absent while the connection has not run or no answer carried the scopes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scope_report: Option<crate::SlackScopeReport>,
}

/// Lifecycle state of an outbound Slack message in the durable outbox ledger.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SlackOutboxStatus {
    #[default]
    Pending,
    InFlight,
    Delivered,
    Failed,
    DeadLetter,
    /// The send may or may not have reached Slack (timeout, dropped connection, or a holder that
    /// stopped mid-send). Never resent automatically, so a reply is never posted twice.
    Ambiguous,
}

/// One durable outbound Slack reply record tracked by the host outbox ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackOutboxEntry {
    pub outbox_id: String,
    pub connection_id: String,
    pub idempotency_key: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub lease_seq: u64,
    pub reply_address: ReplyAddress,
    pub text: String,
    pub status: SlackOutboxStatus,
    pub attempts: u32,
    pub max_attempts: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub next_attempt_at_ms: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub created_at_ms: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub updated_at_ms: u64,
    /// Redacted failure summary; never contains raw credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub slack_message_ts: Option<String>,
}
/// Write-only Slack credentials on a `configure` op. Omitted values keep the stored secret;
/// `clearCredentials` removes all three first. Never returned on any host frame.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackCredentialsInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app_token: Option<crate::secret::SecretPlaintext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_token: Option<crate::secret::SecretPlaintext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub signing_secret: Option<crate::secret::SecretPlaintext>,
    /// User token (`xoxp-`) used only by the search opt-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_token: Option<crate::secret::SecretPlaintext>,
    /// Removes only the user token (search stops working; the bot keeps running).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub clear_user_token: bool,
    #[serde(default)]
    pub clear_credentials: bool,
}

/// One Slack settings operation, carried by the `slack_channel` command (Settings > Channels >
/// Slack). A host serves it when `host_status.slackChannel` is true.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum SlackChannelOp {
    /// The saved connection (none before the first save) and its linked Slack users.
    GetSettings,
    /// Create or update the connection; enabling it starts the Socket Mode bridge.
    Configure {
        /// Absent: this host's one Slack connection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        connection_id: Option<String>,
        enabled: bool,
        auth_mode: SlackAuthMode,
        unlinked_runtime_mode_ceiling: RuntimeMode,
        channel_scope: SlackChannelScope,
        #[serde(default)]
        allowed_channel_ids: Vec<String>,
        #[serde(default)]
        bot_bindings: Vec<SlackBotBinding>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        credentials: Option<SlackCredentialsInput>,
        /// Absent: the saved opt-ins stay.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        tool_opt_ins: Option<crate::SlackToolOptIns>,
    },
    /// Save only the Slack tool opt-ins: carries no token and restarts nothing, so a paired
    /// phone may send it.
    SetToolOptIns {
        /// Absent: this host's one Slack connection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        connection_id: Option<String>,
        /// The workspace shown on the settings card. Older clients omit this guard.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        team_id: Option<String>,
        /// Last committed values seen by the card, absent on legacy clients.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        expected_tool_opt_ins: Option<crate::SlackToolOptIns>,
        tool_opt_ins: crate::SlackToolOptIns,
    },
    /// Save the write-only search user token without touching the bridge. Omit it to clear.
    SetSearchToken {
        connection_id: String,
        team_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        user_token: Option<crate::secret::SecretPlaintext>,
    },
    /// Verify the stored tokens with Slack and report readiness.
    TestPing { connection_id: String },
    /// Drop and re-establish the Socket Mode connection.
    Reconnect { connection_id: String },
    /// Stop the bridge and disable the connection (credentials stay).
    Disconnect { connection_id: String },
    /// A one-time code a Slack user sends the bot in a DM (`link <code>`) to link their account.
    IssueLinkCode { connection_id: String },
    UnlinkUser {
        connection_id: String,
        slack_user_id: String,
    },
    /// The channels the bot can see (public and private, archived left out), for the channel
    /// scope and bot binding pickers. Needs the connection's bridge running; never carries a token.
    ListChannels {
        /// Absent: this host's one Slack connection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        connection_id: Option<String>,
    },
}

/// One Slack channel the bot can see (`list_channels` op).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackChannelSummary {
    pub id: String,
    pub name: String,
    pub is_private: bool,
    /// The bot is in the channel (it only hears channels it is a member of).
    pub is_member: bool,
}

/// A Slack user linked to this GOAT account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackLinkedUserView {
    pub slack_user_id: String,
    pub team_id: String,
    pub goat_account_id: String,
    /// RFC 3339 UTC.
    pub linked_at: String,
}

/// Result of a `test_ping` op. Never carries a token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackPingView {
    pub ok: bool,
    pub ready: bool,
    pub status: SlackConnectionStatus,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_user_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub lease_seq: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub latency_ms: Option<u64>,
}

/// Result of an `issue_link_code` op.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackLinkCodeView {
    pub code: String,
    /// RFC 3339 UTC.
    pub expires_at: String,
}

/// Result of a `slack_channel` command: the connection after the op, plus what the op asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackChannelResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub config: Option<SlackConnectionConfig>,
    #[serde(default)]
    pub linked_users: Vec<SlackLinkedUserView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ping: Option<SlackPingView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub link_code: Option<SlackLinkCodeView>,
    /// `list_channels` op only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub channels: Option<Vec<SlackChannelSummary>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::MAX_SAFE_WIRE_INTEGER;
    use crate::log::InputSource;
    use serde_json::json;

    #[test]
    fn auth_mode_defaults_to_linked_and_roundtrips() {
        assert_eq!(SlackAuthMode::default(), SlackAuthMode::Linked);
        assert_eq!(
            serde_json::to_value(SlackAuthMode::Linked).unwrap(),
            json!("linked")
        );
        assert_eq!(
            serde_json::to_value(SlackAuthMode::Workspace).unwrap(),
            json!("workspace")
        );
    }

    #[test]
    fn connection_config_defaults_and_omits_tokens() {
        let raw = json!({
            "connectionId": "slack-aabbccddeeff",
            "enabled": true,
            "hasAppToken": true,
            "hasBotToken": true,
            "hasSigningSecret": false
        });
        let cfg: SlackConnectionConfig = serde_json::from_value(raw).unwrap();
        assert_eq!(cfg.auth_mode, SlackAuthMode::Linked);
        assert_eq!(
            cfg.unlinked_runtime_mode_ceiling,
            RuntimeMode::ApprovalRequired
        );
        assert_eq!(cfg.channel_scope, SlackChannelScope::All);
        assert_eq!(cfg.status, SlackConnectionStatus::Disabled);
        assert!(cfg.allowed_channel_ids.is_empty());
        assert!(cfg.bot_bindings.is_empty());

        let encoded = serde_json::to_value(&cfg).unwrap();
        let obj = encoded.as_object().unwrap();
        assert!(!obj.contains_key("appToken"));
        assert!(!obj.contains_key("botToken"));
        assert!(!obj.contains_key("signingSecret"));
        assert_eq!(obj["authMode"], json!("linked"));
        assert_eq!(
            obj["unlinkedRuntimeModeCeiling"],
            json!("approval-required")
        );
    }

    #[test]
    fn channel_scope_resolve_prefers_explicit_and_infers_listed_for_nonempty() {
        assert_eq!(
            SlackChannelScope::resolve(None, &[]),
            SlackChannelScope::All
        );
        assert_eq!(
            SlackChannelScope::resolve(None, &["C123".into()]),
            SlackChannelScope::Listed
        );
        assert_eq!(
            SlackChannelScope::resolve(Some(SlackChannelScope::All), &["C123".into()]),
            SlackChannelScope::All
        );
    }

    #[test]
    fn lease_state_and_outbox_enforce_safe_u64() {
        let lease = SlackLeaseState {
            connection_id: "slack-1".into(),
            lease_key: "slack.socket/slack-1".into(),
            holder_machine_id: Some("mac-1".into()),
            lease_seq: 42,
            acquired_at_ms: Some(1_700_000_000_000),
            expires_at_ms: Some(1_700_000_015_000),
            active: true,
        };
        let encoded = serde_json::to_value(&lease).unwrap();
        assert_eq!(
            serde_json::from_value::<SlackLeaseState>(encoded).unwrap(),
            lease
        );

        let too_large = SlackLeaseState {
            lease_seq: MAX_SAFE_WIRE_INTEGER + 1,
            ..lease
        };
        assert!(serde_json::to_value(&too_large).is_err());

        let outbox = SlackOutboxEntry {
            outbox_id: "outbox-1".into(),
            connection_id: "slack-1".into(),
            idempotency_key: "idem-1".into(),
            lease_seq: 42,
            reply_address: ReplyAddress {
                channel_id: "C123".into(),
                thread_ts: Some("1700000000.000100".into()),
                team_id: Some("T123".into()),
                reply_broadcast: false,
            },
            text: "hello".into(),
            status: SlackOutboxStatus::DeadLetter,
            attempts: 5,
            max_attempts: 5,
            next_attempt_at_ms: 1_700_000_050_000,
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_050_000,
            last_error: Some("rate limited".into()),
            slack_message_ts: None,
        };
        let encoded_outbox = serde_json::to_value(&outbox).unwrap();
        assert_eq!(encoded_outbox["status"], json!("dead_letter"));
        assert_eq!(
            serde_json::from_value::<SlackOutboxEntry>(encoded_outbox).unwrap(),
            outbox
        );
    }

    #[test]
    fn input_source_slack_roundtrips_and_is_human() {
        let src = InputSource::Slack {
            connection_id: "slack-1".into(),
            team_id: "T123".into(),
            team_name: Some("Lidge Studio".into()),
            channel_id: "C456".into(),
            channel_name: Some("eng".into()),
            user_id: "U789".into(),
            user_name: Some("Jun".into()),
            is_direct_message: Some(false),
            thread_ts: Some("1700000000.000100".into()),
            message_ts: "1700000001.000200".into(),
            reply_address: ReplyAddress {
                channel_id: "C456".into(),
                thread_ts: Some("1700000000.000100".into()),
                team_id: Some("T123".into()),
                reply_broadcast: false,
            },
        };
        assert!(src.is_human());
        assert!(InputSource::User.is_human());
        assert!(!InputSource::System.is_human());

        let encoded = serde_json::to_value(&src).unwrap();
        assert_eq!(encoded["kind"], json!("slack"));
        assert_eq!(encoded["connectionId"], json!("slack-1"));
        assert_eq!(encoded["teamName"], json!("Lidge Studio"));
        assert_eq!(encoded["channelName"], json!("eng"));
        assert_eq!(encoded["userName"], json!("Jun"));
        assert_eq!(encoded["isDirectMessage"], json!(false));
        assert_eq!(encoded["replyAddress"]["channelId"], json!("C456"));
        assert_eq!(serde_json::from_value::<InputSource>(encoded).unwrap(), src);

        // Old-log format without optional provenance fields still decodes cleanly.
        let legacy: InputSource = serde_json::from_value(json!({
            "kind": "slack",
            "connectionId": "slack-1",
            "teamId": "T123",
            "channelId": "C456",
            "userId": "U789",
            "messageTs": "1700000001.000200",
            "replyAddress": { "channelId": "C456" }
        }))
        .unwrap();
        assert!(matches!(
            legacy,
            InputSource::Slack {
                team_name: None,
                channel_name: None,
                user_name: None,
                is_direct_message: None,
                ..
            }
        ));
    }
}
