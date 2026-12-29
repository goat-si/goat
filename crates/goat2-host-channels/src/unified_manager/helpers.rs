//! Shared platform-routing guards, ping builder, and redacted error mappers for
//! `unified_manager`.

use std::time::Instant;

use goat2_contracts::{
    BotChannelOp, ChannelConnectionConfig, ChannelConnectionStatus, ChannelPingView,
    ChannelPlatform,
};

use crate::bridge_client::BridgeError;
use crate::discord::DiscordManagerError;
use crate::slack::{SlackChannelManager, SlackManagerError};
use crate::telegram::TelegramManagerError;

use super::UnifiedChannelError;

pub(in crate::unified_manager) fn make_ping(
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

/// The platform a connection op names (`list_connections` may name any platform, sidecar included:
/// a sidecar has no connections, so it lists none).
pub(super) fn op_platform(op: &BotChannelOp) -> Option<ChannelPlatform> {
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
pub(super) fn sidecar_connection_op_error() -> UnifiedChannelError {
    UnifiedChannelError::InvalidRequest(
        "Sidecar slots have no connections; use the sidecar slot operations".into(),
    )
}

pub(super) fn non_empty(v: Option<&str>) -> Option<&str> {
    v.map(str::trim).filter(|s| !s.is_empty())
}

pub(super) fn map_bridge_err(err: BridgeError) -> UnifiedChannelError {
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

pub(in crate::unified_manager) fn map_slack_err(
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

pub(super) fn map_discord_err(err: DiscordManagerError) -> UnifiedChannelError {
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

pub(super) fn map_telegram_err(err: TelegramManagerError) -> UnifiedChannelError {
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
