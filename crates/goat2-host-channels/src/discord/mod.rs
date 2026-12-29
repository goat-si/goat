//! Native Discord channel adapter: Gateway v10 WebSocket, REST v10 client, dynamic bucket rate
//! limiting, CJK-safe formatting/chunking, SQLite WAL state/outbox store, lease fencing, and
//! `DiscordChannelManager` supporting both 1-Click OAuth Managed and BYOB Bot Token modes.

mod auth_store;
mod bot_mentions;
pub mod config_store;
pub mod format;
pub mod gateway;
pub mod manager;
mod manager_inbound;
#[cfg(test)]
mod manager_tests;
mod outbox_store;
pub mod rate_limit;
pub mod rest;
mod rest_interactions;
mod rest_live;
#[cfg(test)]
mod tests;
pub mod tools;

use std::fmt;
use std::sync::LazyLock;

use goat2_contracts::{ChannelAttachmentCapability, ChannelConnectionMode};
pub use goat2_control::lease_client::{
    InMemoryLeaseBackend as InMemoryDiscordLeaseBackend, LeaseBackend as DiscordLeaseBackend,
    LeaseError as DiscordLeaseError,
};
use goat2_control::lease_client::{
    LeaseCoordinator, LeaseLabel, LeasePlatform, LeaseSnapshot, lease_key,
};
use regex::Regex;
use zeroize::Zeroizing;

pub use self::config_store::{
    DISCORD_DEDUP_TTL_MS, DISCORD_LINK_CODE_TTL_MS, DISCORD_LINK_LOCKOUT_MS,
    DISCORD_LINK_MAX_ATTEMPTS, DiscordConversation, DiscordDedupKeyKind,
    DiscordOutboxEnqueueOutcome, DiscordOutboxEnqueueRequest, DiscordOutboxEntry,
    DiscordOutboxStatus, DiscordStateStore, DiscordStoreError, IssuedDiscordLinkCode,
    LinkedDiscordUser, PersistedDiscordConnection, RedeemLinkOutcome,
};
pub use self::format::{
    DISCORD_MAX_MESSAGE_CHARS, DiscordAllowedMentions, REACTION_DONE, REACTION_ERROR,
    REACTION_STOPPED, REACTION_THINKING, allowed_mentions_none, chunk_discord_message,
    convert_markdown_tables_to_bullets, encode_reaction_emoji, format_and_chunk_discord_message,
    sanitize_discord_mentions,
};
pub use self::gateway::{
    DISCORD_DEFAULT_INTENTS, DiscordGatewayInteraction, DiscordGatewayMessage,
    DiscordMessageAttachment, DiscordQuotedReference, GatewayAction, GatewayDispatch, GatewayError,
    GatewayFrame, GatewayLoopEvent, GatewaySessionState, INTENT_DIRECT_MESSAGES,
    INTENT_GUILD_MESSAGES, INTENT_GUILDS, INTENT_MESSAGE_CONTENT, parse_gateway_frame,
    run_gateway_loop,
};
pub use self::manager::{
    AcceptedDiscordInput, DiscordAuthDenyReason, DiscordBotCatalog, DiscordBridgeUnbinder,
    DiscordChannelManager, DiscordCompleteOAuthRequest, DiscordConfigureByobRequest,
    DiscordDedupKeys, DiscordInboundEvent, DiscordIngestOutcome, DiscordManagerError,
    DiscordRemoveResult, DiscordUnlinkResult, DiscordUpdateRoutingRequest,
};
pub(crate) use self::manager_inbound::extract_discord_link_code;
pub use self::rate_limit::{
    DISCORD_DEFAULT_RETRY_AFTER_MS, DISCORD_GLOBAL_RPS, DISCORD_MAX_RETRY_AFTER_MS,
    DiscordRateLimitHeaders, DiscordRateLimiter, DiscordRateLimiterStats,
};
pub use self::rest::{
    DISCORD_API_BASE_URL, DISCORD_BYOB_PERMISSIONS, DiscordApiClient, DiscordBotIdentity,
    DiscordGatewayBotInfo, DiscordOutboundFile, DiscordRestClient, DiscordRestError,
    DiscordSendMessageRequest, SendOutcome, build_byob_invite_url,
};
pub use self::rest_live::{DiscordLiveCall, DiscordReplySlot};
pub(crate) use self::rest_live::{EPHEMERAL, SILENT};

/// Default TTL (milliseconds) for a Discord connection control lease.
pub const DEFAULT_DISCORD_LEASE_TTL_MS: u64 = 15_000;

/// Exact capability note surfaced for Managed OAuth2 Discord connections (§5.3).
pub const DISCORD_MANAGED_ATTACHMENT_NOTE: &str = "Use /goat, /new, and /link slash commands in Discord (plain DMs require BYOB). Direct inbound files & active interaction replies; switch to BYOB Bot Token for ambient outbound file uploads.";

/// Zeroized Discord credential wrapper whose `Debug` output never reveals secret bytes.
#[derive(Clone)]
pub struct SecretToken(Zeroizing<String>);

impl SecretToken {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    pub fn expose(&self) -> &str {
        self.0.as_str()
    }

    /// Builds a sensitive `Authorization: Bot <token>` header value for Discord REST v10.
    pub fn bot_auth_header(&self) -> Option<reqwest::header::HeaderValue> {
        let trimmed = self.expose().trim();
        if trimmed.is_empty() {
            return None;
        }
        let line = Zeroizing::new(format!("Bot {trimmed}"));
        let mut val = reqwest::header::HeaderValue::from_str(line.as_str()).ok()?;
        val.set_sensitive(true);
        Some(val)
    }
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretToken([redacted])")
    }
}

/// Secret store key for a Discord connection's BYOB Bot Token.
pub fn bot_token_secret_name(connection_id: &str) -> String {
    format!("discord-{connection_id}-bot-token")
}

/// Secret store key for an optional Discord interaction public key.
pub fn public_key_secret_name(connection_id: &str) -> String {
    format!("discord-{connection_id}-public-key")
}

/// Canonical control-plane lease key for a Discord connection (`discord.conn/<id>`).
pub fn discord_lease_key(connection_id: &str) -> String {
    lease_key::<DiscordLease>(connection_id)
}

/// Returns the honest per-mode attachment capability descriptor for Discord (§5.3).
pub fn attachment_capability_for_mode(mode: ChannelConnectionMode) -> ChannelAttachmentCapability {
    match mode {
        ChannelConnectionMode::Byob => ChannelAttachmentCapability {
            inbound_direct: true,
            outbound_direct: true,
            note: None,
        },
        ChannelConnectionMode::OAuthManaged => ChannelAttachmentCapability {
            inbound_direct: true,
            outbound_direct: false,
            note: Some(DISCORD_MANAGED_ATTACHMENT_NOTE.to_owned()),
        },
    }
}

static DISCORD_BOT_TOKEN_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"[MN][A-Za-z0-9_-]{20,28}\.[A-Za-z0-9_-]{4,8}\.[A-Za-z0-9_-]{20,}").ok()
});
static DISCORD_BOT_HEADER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\bBot[ \t]+[A-Za-z0-9_.\-]{16,}").ok());

/// Redacts Discord bot tokens, `Bot <token>` headers, explicit extra secret needles, and generic
/// credentials via `goat2-secret-redaction`.
pub fn redact_discord_error(raw: &str, extra_secrets: &[&str]) -> String {
    let replacement = goat2_secret_redaction::replacement();
    let without_exact =
        goat2_secret_redaction::redact_exact_needles(raw, extra_secrets, replacement);
    let without_header = match DISCORD_BOT_HEADER_RE.as_ref() {
        Some(re) => re.replace_all(&without_exact, format!("Bot {replacement}")),
        None => std::borrow::Cow::Borrowed(without_exact.as_str()),
    };
    let without_token = match DISCORD_BOT_TOKEN_RE.as_ref() {
        Some(re) => re.replace_all(&without_header, replacement),
        None => std::borrow::Cow::Borrowed(without_header.as_ref()),
    };
    goat2_secret_redaction::redact_text(&without_token)
}

// -----------------------------------------------------------------------------
// Control-plane lease fencing (`discord.conn/<id>`)
// -----------------------------------------------------------------------------

/// Coordinates `discord.conn/<connection_id>` ownership and monotonic `lease_seq` fencing.
pub type DiscordLeaseCoordinator = LeaseCoordinator<DiscordLease>;

/// Current state of a `discord.conn/<connection_id>` lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordLeaseState {
    pub connection_id: String,
    pub lease_key: String,
    pub holder_machine_id: Option<String>,
    pub lease_seq: u64,
    pub expires_at_ms: Option<u64>,
    pub active: bool,
}

/// Discord's part of the shared lease client.
pub struct DiscordLease;

impl LeasePlatform for DiscordLease {
    const KEY_PREFIX: &'static str = "discord.conn";
    const LABEL: LeaseLabel = LeaseLabel {
        lease: "discord lease",
        fence: "discord lease fence",
    };
    const DEFAULT_TTL_MS: u64 = DEFAULT_DISCORD_LEASE_TTL_MS;
    type State = DiscordLeaseState;

    fn state(snapshot: LeaseSnapshot) -> DiscordLeaseState {
        DiscordLeaseState {
            connection_id: snapshot.connection_id,
            lease_key: snapshot.lease_key,
            holder_machine_id: snapshot.holder_machine_id,
            lease_seq: snapshot.lease_seq,
            expires_at_ms: snapshot.expires_at_ms,
            active: snapshot.active,
        }
    }
}

#[cfg(test)]
mod lease_tests {
    use super::*;

    /// Every labelled error text, in one fixed order.
    fn error_texts() -> [String; 5] {
        let leases = DiscordLeaseCoordinator::in_memory();
        let refused = |holder, seq, now| {
            leases
                .verify_fence("c1", holder, seq, now)
                .unwrap_err()
                .to_string()
        };
        let not_held = refused("mac-a", 1, 1_000);
        assert_eq!(leases.acquire("c1", "mac-a", 1_000).unwrap().lease_seq, 1);
        let held = leases.acquire("c1", "mac-b", 2_000).unwrap_err();
        [
            not_held,
            held.to_string(),
            refused("mac-a", 0, 2_000),
            refused("mac-b", 1, 2_000),
            refused("mac-a", 1, 16_000),
        ]
    }

    #[test]
    fn errors_name_the_platform() {
        assert_eq!(
            error_texts(),
            [
                "discord lease is not held",
                "discord lease is currently held by mac-a (fence 1)",
                "stale discord lease fence 0 (current: Some(1))",
                "discord lease holder mismatch: expected mac-b, actual mac-a",
                "discord lease fence 1 expired at 16000 (now 16000)",
            ]
        );
    }

    #[test]
    fn state_carries_the_platform_key() {
        let leases = DiscordLeaseCoordinator::in_memory();
        leases.acquire("c1", "mac-a", 1_000).unwrap();
        let held = DiscordLeaseState {
            connection_id: "c1".to_owned(),
            lease_key: "discord.conn/c1".to_owned(),
            holder_machine_id: Some("mac-a".to_owned()),
            lease_seq: 1,
            expires_at_ms: Some(17_000),
            active: true,
        };
        assert_eq!(leases.renew("c1", "mac-a", 1, 2_000).unwrap(), held);
        assert_eq!(leases.current_state("c1", 2_000).unwrap(), Some(held));

        leases.release("c1", "mac-a", 1, 3_000).unwrap();
        assert_eq!(leases.current_state("c1", 3_000).unwrap(), None);
    }
}
