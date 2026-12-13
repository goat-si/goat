//! Native Discord channel adapter: Gateway v10 WebSocket, REST v10 client, dynamic bucket rate
//! limiting, CJK-safe formatting/chunking, SQLite WAL state/outbox store, lease fencing, and
//! `DiscordChannelManager` supporting both 1-Click OAuth Managed and BYOB Bot Token modes.

mod auth_store;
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
#[cfg(test)]
mod tests;
pub mod tools;
pub mod voice_rejoin;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, LazyLock, Mutex};

use goat2_contracts::{ChannelAttachmentCapability, ChannelConnectionMode};
use goat2_control::state::{Command, ControlEntry, ControlState, Lease, Response};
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
    DiscordMessageAttachment, GatewayAction, GatewayDispatch, GatewayError, GatewayFrame,
    GatewayLoopEvent, GatewaySessionState, INTENT_DIRECT_MESSAGES, INTENT_GUILD_MESSAGES,
    INTENT_GUILDS, INTENT_MESSAGE_CONTENT, parse_gateway_frame, run_gateway_loop,
    run_gateway_loop_with_voice,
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
pub use self::voice_rejoin::{
    DiscordVoiceServerUpdate, DiscordVoiceStateUpdate, INTENT_GUILD_VOICE_STATES,
    MAX_CONSECUTIVE_REJOIN_ATTEMPTS, OP_VOICE_STATE_UPDATE, VoiceChannelTarget, VoiceCloseRecovery,
    VoiceCommand, VoiceMembershipState, VoiceRejoinEvent, VoiceRejoinManager,
    VoiceSessionCredentials, classify_voice_close_code,
};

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
    format!("discord.conn/{connection_id}")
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

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscordLeaseError {
    #[error("discord lease is currently held by {holder} (fence {current_fence})")]
    HeldByOther {
        holder: String,
        current_fence: u64,
        expires_at_ms: u64,
    },
    #[error("stale discord lease fence {expected} (current: {current:?})")]
    StaleFence { expected: u64, current: Option<u64> },
    #[error("discord lease fence {lease_seq} expired at {expires_at_ms} (now {now_ms})")]
    Expired {
        lease_seq: u64,
        expires_at_ms: u64,
        now_ms: u64,
    },
    #[error("discord lease is not held")]
    NotHeld,
    #[error("discord lease holder mismatch: expected {expected}, actual {actual}")]
    WrongHolder { expected: String, actual: String },
    #[error("lease backend error: {0}")]
    Backend(String),
}

pub trait DiscordLeaseBackend: Send + Sync {
    fn apply_command(&self, now_ms: u64, cmd: Command) -> Result<Response, DiscordLeaseError>;
    fn current_lease(&self, key: &str) -> Result<Option<Lease>, DiscordLeaseError>;
    fn clock_ms(&self) -> Result<u64, DiscordLeaseError>;
    fn seed_min_fence(&self, _min_fence: u64) {}
}

struct InMemoryLeaseState {
    next_index: u64,
    state: ControlState,
}

/// Deterministic single-node [`DiscordLeaseBackend`] backed by [`ControlState`].
pub struct InMemoryDiscordLeaseBackend {
    inner: Mutex<InMemoryLeaseState>,
}

impl Default for InMemoryDiscordLeaseBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryDiscordLeaseBackend {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(InMemoryLeaseState {
                next_index: 1,
                state: ControlState::default(),
            }),
        }
    }
}

impl DiscordLeaseBackend for InMemoryDiscordLeaseBackend {
    fn apply_command(&self, now_ms: u64, cmd: Command) -> Result<Response, DiscordLeaseError> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let index = guard.next_index;
        guard.next_index = guard.next_index.saturating_add(1);
        let entry = ControlEntry::new(now_ms, &cmd);
        Ok(guard.state.apply(index, &entry))
    }

    fn current_lease(&self, key: &str) -> Result<Option<Lease>, DiscordLeaseError> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        Ok(guard.state.leases.get(key).cloned())
    }

    fn clock_ms(&self) -> Result<u64, DiscordLeaseError> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        Ok(guard.state.clock_ms)
    }

    fn seed_min_fence(&self, min_fence: u64) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.next_index = guard.next_index.max(min_fence.saturating_add(1));
    }
}

/// Coordinates `discord.conn/<connection_id>` ownership and monotonic `lease_seq` fencing.
pub struct DiscordLeaseCoordinator {
    backend: Arc<dyn DiscordLeaseBackend>,
    default_ttl_ms: u64,
    highest_seen: Mutex<BTreeMap<String, u64>>,
}

impl DiscordLeaseCoordinator {
    pub fn new(backend: Arc<dyn DiscordLeaseBackend>) -> Self {
        Self {
            backend,
            default_ttl_ms: DEFAULT_DISCORD_LEASE_TTL_MS,
            highest_seen: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn in_memory() -> Self {
        Self::new(Arc::new(InMemoryDiscordLeaseBackend::new()))
    }

    pub fn acquire(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        now_ms: u64,
    ) -> Result<DiscordLeaseState, DiscordLeaseError> {
        self.acquire_with_ttl(
            connection_id,
            holder_machine_id,
            self.default_ttl_ms,
            now_ms,
        )
    }

    pub fn acquire_with_ttl(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        ttl_ms: u64,
        now_ms: u64,
    ) -> Result<DiscordLeaseState, DiscordLeaseError> {
        let key = discord_lease_key(connection_id);
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseAcquire {
                key: key.clone(),
                holder: holder_machine_id.to_owned(),
                ttl_ms: ttl_ms.max(1),
            },
        )?;
        match resp {
            Response::LeaseGranted {
                fence,
                expires_at_ms,
            } => {
                self.record_highest(connection_id, fence);
                Ok(DiscordLeaseState {
                    connection_id: connection_id.to_owned(),
                    lease_key: key,
                    holder_machine_id: Some(holder_machine_id.to_owned()),
                    lease_seq: fence,
                    expires_at_ms: Some(expires_at_ms),
                    active: true,
                })
            }
            Response::LeaseHeld {
                holder,
                fence,
                expires_at_ms,
            } => {
                self.record_highest(connection_id, fence);
                Err(DiscordLeaseError::HeldByOther {
                    holder,
                    current_fence: fence,
                    expires_at_ms,
                })
            }
            other => Err(DiscordLeaseError::Backend(format!(
                "unexpected LeaseAcquire response: {other:?}"
            ))),
        }
    }

    pub fn renew(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<DiscordLeaseState, DiscordLeaseError> {
        let key = discord_lease_key(connection_id);
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseRenew {
                key: key.clone(),
                holder: holder_machine_id.to_owned(),
                fence: lease_seq,
                ttl_ms: self.default_ttl_ms,
            },
        )?;
        match resp {
            Response::LeaseGranted {
                fence,
                expires_at_ms,
            } => {
                self.record_highest(connection_id, fence);
                Ok(DiscordLeaseState {
                    connection_id: connection_id.to_owned(),
                    lease_key: key,
                    holder_machine_id: Some(holder_machine_id.to_owned()),
                    lease_seq: fence,
                    expires_at_ms: Some(expires_at_ms),
                    active: true,
                })
            }
            Response::StaleFence { current } => {
                if let Some(c) = current {
                    self.record_highest(connection_id, c);
                }
                Err(DiscordLeaseError::StaleFence {
                    expected: lease_seq,
                    current: current.or_else(|| self.highest_fence(connection_id)),
                })
            }
            other => Err(DiscordLeaseError::Backend(format!(
                "unexpected LeaseRenew response: {other:?}"
            ))),
        }
    }

    pub fn release(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<(), DiscordLeaseError> {
        let key = discord_lease_key(connection_id);
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseRelease {
                key,
                holder: holder_machine_id.to_owned(),
                fence: lease_seq,
            },
        )?;
        match resp {
            Response::LeaseReleased => {
                self.record_highest(connection_id, lease_seq);
                Ok(())
            }
            Response::StaleFence { current } => {
                if let Some(c) = current {
                    self.record_highest(connection_id, c);
                }
                Err(DiscordLeaseError::StaleFence {
                    expected: lease_seq,
                    current,
                })
            }
            other => Err(DiscordLeaseError::Backend(format!(
                "unexpected LeaseRelease response: {other:?}"
            ))),
        }
    }

    pub fn verify_fence(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<(), DiscordLeaseError> {
        if lease_seq == 0 {
            return Err(DiscordLeaseError::StaleFence {
                expected: 0,
                current: self.highest_fence(connection_id),
            });
        }
        if let Some(highest) = self.highest_fence(connection_id)
            && lease_seq < highest
        {
            return Err(DiscordLeaseError::StaleFence {
                expected: lease_seq,
                current: Some(highest),
            });
        }

        let key = discord_lease_key(connection_id);
        let Some(lease) = self.backend.current_lease(&key)? else {
            return Err(match self.highest_fence(connection_id) {
                Some(highest) => DiscordLeaseError::StaleFence {
                    expected: lease_seq,
                    current: Some(highest),
                },
                None => DiscordLeaseError::NotHeld,
            });
        };
        self.record_highest(connection_id, lease.fence);
        if lease.fence != lease_seq {
            return Err(DiscordLeaseError::StaleFence {
                expected: lease_seq,
                current: Some(lease.fence),
            });
        }
        if lease.holder != holder_machine_id {
            return Err(DiscordLeaseError::WrongHolder {
                expected: holder_machine_id.to_owned(),
                actual: lease.holder,
            });
        }
        let effective_now = self.backend.clock_ms()?.max(now_ms);
        if effective_now >= lease.expires_at_ms {
            return Err(DiscordLeaseError::Expired {
                lease_seq,
                expires_at_ms: lease.expires_at_ms,
                now_ms: effective_now,
            });
        }
        Ok(())
    }

    pub fn current_state(
        &self,
        connection_id: &str,
        now_ms: u64,
    ) -> Result<Option<DiscordLeaseState>, DiscordLeaseError> {
        let key = discord_lease_key(connection_id);
        let effective_now = self.backend.clock_ms()?.max(now_ms);
        if let Some(lease) = self.backend.current_lease(&key)? {
            self.record_highest(connection_id, lease.fence);
            return Ok(Some(DiscordLeaseState {
                connection_id: connection_id.to_owned(),
                lease_key: key,
                holder_machine_id: Some(lease.holder),
                lease_seq: lease.fence,
                expires_at_ms: Some(lease.expires_at_ms),
                active: effective_now < lease.expires_at_ms,
            }));
        }
        Ok(None)
    }

    pub fn highest_fence(&self, connection_id: &str) -> Option<u64> {
        self.highest_seen
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(connection_id)
            .copied()
    }

    fn record_highest(&self, connection_id: &str, fence: u64) {
        let mut map = self.highest_seen.lock().unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(connection_id.to_owned()).or_insert(0);
        if fence > *entry {
            *entry = fence;
        }
    }
}
