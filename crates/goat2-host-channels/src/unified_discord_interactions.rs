//! Bounded, zeroized in-memory tracker for active Discord interaction webhook tokens.
//!
//! Interaction tokens have a 15-minute Discord validity window and are NEVER persisted plaintext
//! in SQLite. This tracker coordinates both Managed (bridge relay) and BYOB (direct REST) Discord
//! outbox flushing so deferred `{ type: 5 }` interactions resolve via `PATCH .../messages/@original`
//! on the first chunk/notice and `POST /webhooks/{appId}/{token}` on subsequent chunks.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};

use zeroize::Zeroizing;

use crate::bridge_client::BridgeError;
use crate::discord::rest::SendOutcome;
use crate::live_progress::discord::OriginalReply;

/// 14-minute safety margin under Discord's 15-minute interaction token TTL.
pub(super) const DISCORD_INTERACTION_TTL_MS: u64 = 14 * 60 * 1000;
const MAX_TRACKED_NOTICES: usize = 256;
const MAX_TRACKED_THREADS: usize = 256;
const MAX_PENDING_PER_THREAD: usize = 8;

#[derive(Clone)]
pub(super) struct PendingDiscordInteraction {
    pub(super) application_id: String,
    pub(super) interaction_token: Zeroizing<String>,
    /// Owned bridge scope (`guildId` for guild interactions, `user:<senderId>` for Bot DMs).
    pub(super) external_scope_id: String,
    pub(super) is_direct_message: bool,
    pub(super) ephemeral: bool,
    /// Its `@original` message, shared with live progress.
    pub(super) original: Arc<OriginalReply>,
    pub(super) expires_at_ms: u64,
}

impl fmt::Debug for PendingDiscordInteraction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingDiscordInteraction")
            .field("application_id", &self.application_id)
            .field("interaction_token", &"[redacted]")
            .field("external_scope_id", &self.external_scope_id)
            .field("is_direct_message", &self.is_direct_message)
            .field("ephemeral", &self.ephemeral)
            .field("spent", &self.original.spent())
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

#[derive(Default)]
struct TrackerInner {
    by_notice_key: BTreeMap<(String, String), PendingDiscordInteraction>,
    by_thread: BTreeMap<String, VecDeque<PendingDiscordInteraction>>,
}

#[derive(Default)]
pub(super) struct DiscordInteractionTracker {
    inner: Mutex<TrackerInner>,
}

impl DiscordInteractionTracker {
    pub(super) fn insert_notice(
        &self,
        connection_id: &str,
        idempotency_key: &str,
        pending: PendingDiscordInteraction,
        now_ms: u64,
    ) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        prune_locked(&mut g, now_ms);
        while g.by_notice_key.len() >= MAX_TRACKED_NOTICES {
            if let Some(first_key) = g.by_notice_key.keys().next().cloned() {
                g.by_notice_key.remove(&first_key);
            } else {
                break;
            }
        }
        g.by_notice_key.insert(
            (connection_id.to_owned(), idempotency_key.to_owned()),
            pending,
        );
    }

    pub(super) fn remove_notice(&self, connection_id: &str, idempotency_key: &str) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        g.by_notice_key
            .remove(&(connection_id.to_owned(), idempotency_key.to_owned()));
    }

    /// False when the thread still has this interaction: a redelivered command.
    pub(super) fn push_thread_interaction(
        &self,
        thread_id: &str,
        pending: PendingDiscordInteraction,
        now_ms: u64,
    ) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        prune_locked(&mut g, now_ms);
        let token = pending.interaction_token.as_str();
        if g.by_thread
            .get(thread_id)
            .is_some_and(|q| q.iter().any(|e| e.interaction_token.as_str() == token))
        {
            return false;
        }
        if !g.by_thread.contains_key(thread_id) {
            while g.by_thread.len() >= MAX_TRACKED_THREADS {
                if let Some(first_key) = g.by_thread.keys().next().cloned() {
                    g.by_thread.remove(&first_key);
                } else {
                    break;
                }
            }
        }
        let queue = g.by_thread.entry(thread_id.to_owned()).or_default();
        // Drop used-up older entries when a new turn arrives on the same thread so the
        // fresh interaction's deferred spinner gets resolved first.
        while queue.front().is_some_and(|e| e.original.spent()) {
            queue.pop_front();
        }
        while queue.len() >= MAX_PENDING_PER_THREAD {
            queue.pop_front();
        }
        queue.push_back(pending);
        true
    }

    pub(super) fn rekey_thread_interaction(
        &self,
        old_tid: &str,
        new_tid: &str,
        token: &str,
        now_ms: u64,
    ) {
        if old_tid == new_tid {
            return;
        }
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let moved = g.by_thread.get_mut(old_tid).and_then(|q| {
            let pos = q
                .iter()
                .position(|e| e.interaction_token.as_str() == token)?;
            q.remove(pos)
        });
        if g.by_thread.get(old_tid).is_some_and(VecDeque::is_empty) {
            g.by_thread.remove(old_tid);
        }
        if let Some(item) = moved {
            drop(g);
            self.push_thread_interaction(new_tid, item, now_ms);
        }
    }

    pub(super) fn remove_thread_token(&self, thread_id: &str, token: &str) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(q) = g.by_thread.get_mut(thread_id) {
            q.retain(|e| e.interaction_token.as_str() != token);
            if q.is_empty() {
                g.by_thread.remove(thread_id);
            }
        }
    }

    /// Evicts used-up interaction tokens on a thread when an ambient plain message arrives
    /// so replies to the plain message do not reuse a stale slash command interaction webhook.
    pub(super) fn evict_edited_for_thread(&self, thread_id: &str) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(q) = g.by_thread.get_mut(thread_id) {
            q.retain(|e| !e.original.spent());
            if q.is_empty() {
                g.by_thread.remove(thread_id);
            }
        }
    }

    pub(super) fn peek_for_outbox(
        &self,
        connection_id: &str,
        idempotency_key: &str,
        now_ms: u64,
    ) -> Option<PendingDiscordInteraction> {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        prune_locked(&mut g, now_ms);
        if let Some(item) = g
            .by_notice_key
            .get(&(connection_id.to_owned(), idempotency_key.to_owned()))
        {
            return Some(item.clone());
        }
        let tid = parse_reply_thread_id(idempotency_key)?;
        g.by_thread.get(tid).and_then(|q| q.front().cloned())
    }

    /// The interaction whose reply shows this progress message.
    pub(super) fn showing(&self, message: &str, now_ms: u64) -> Option<PendingDiscordInteraction> {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        prune_locked(&mut g, now_ms);
        g.by_thread
            .values()
            .flatten()
            .find(|e| e.original.shows(message))
            .cloned()
    }

    pub(super) fn remove_for_outbox(
        &self,
        connection_id: &str,
        idempotency_key: &str,
        token: &str,
    ) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let notice_key = (connection_id.to_owned(), idempotency_key.to_owned());
        if g.by_notice_key
            .get(&notice_key)
            .is_some_and(|e| e.interaction_token.as_str() == token)
        {
            g.by_notice_key.remove(&notice_key);
            return;
        }
        if let Some(tid) = parse_reply_thread_id(idempotency_key)
            && let Some(q) = g.by_thread.get_mut(tid)
        {
            q.retain(|e| e.interaction_token.as_str() != token);
            if q.is_empty() {
                g.by_thread.remove(tid);
            }
        }
    }
}

fn prune_locked(g: &mut TrackerInner, now_ms: u64) {
    g.by_notice_key.retain(|_, v| v.expires_at_ms > now_ms);
    g.by_thread.retain(|_, q| {
        q.retain(|v| v.expires_at_ms > now_ms);
        !q.is_empty()
    });
}

/// Extracts `thread_id` from durable outbox idempotency keys of shape `reply:<tid>:<seq>#<idx>`
/// or `reply:<tid>:<seq>`.
pub(super) fn parse_reply_thread_id(idempotency_key: &str) -> Option<&str> {
    let rest = idempotency_key.strip_prefix("reply:")?;
    let (tid, _) = rest.rsplit_once(':')?;
    let trimmed = tid.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Returns `true` ONLY for explicit Discord upstream expired/unknown interaction webhook errors,
/// NEVER for bridge host-JWT `401` (`invalid_entitlement`, `token_revoked`, etc.).
pub(super) fn is_managed_discord_interaction_expired(err: &BridgeError) -> bool {
    match err {
        BridgeError::HttpStatus { status, code, .. } => {
            matches!(
                code.as_str(),
                "discord_upstream_10015" | "discord_upstream_10062" | "discord_upstream_50027"
            ) || (code == "discord_upstream_error" && *status == 404)
        }
        _ => false,
    }
}

pub(super) fn is_byob_discord_interaction_expired(outcome: &SendOutcome) -> bool {
    matches!(
        outcome,
        SendOutcome::Permanent { status: 404, .. }
            | SendOutcome::Permanent {
                code: Some(10015 | 10062 | 50027),
                ..
            }
    )
}

/// Someone deleted the reply itself; its interaction still takes follow-up messages.
const UNKNOWN_MESSAGE: u64 = 10008;

pub(super) fn is_managed_original_gone(res: &Result<serde_json::Value, BridgeError>) -> bool {
    matches!(res, Err(BridgeError::HttpStatus { code, .. })
        if code.strip_prefix("discord_upstream_") == Some(&UNKNOWN_MESSAGE.to_string()))
}

pub(super) fn is_byob_original_gone(outcome: &SendOutcome) -> bool {
    matches!(
        outcome,
        SendOutcome::Permanent {
            code: Some(UNKNOWN_MESSAGE),
            ..
        }
    )
}
