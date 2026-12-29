//! Bounded pending OAuth / Telegram deep-link state store with atomic 0600 disk persistence.

use std::collections::VecDeque;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::{BotId, ChannelOAuthStartResult, ChannelPlatform};
use ring::rand::SystemRandom;
use serde::{Deserialize, Serialize};

use crate::util::now_ms;

use super::{
    BridgeError, MAX_PENDING_CHANNEL_OAUTH, PENDING_CHANNEL_OAUTH_TTL_MS, pkce_s256_challenge,
    rand_b64,
};

/// What `/v1/channels/{slack,discord}/oauth/init` answered: the start result shown to the client and the
/// bridge's transaction reference (`stateJti`), which browser callbacks carry back as `state_ref`.
#[derive(Clone, Debug)]
pub struct BridgeOAuthInit {
    pub start: ChannelOAuthStartResult,
    pub state_ref: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingOAuthAck {
    pub connection_id: String,
    pub handoff_code: String,
    pub ack_state: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PendingChannelOAuth {
    pub state: String,
    pub platform: ChannelPlatform,
    pub connection_id: String,
    pub target_bot_id: Option<BotId>,
    pub callback_target: String,
    pub code_verifier: Option<String>,
    pub code_challenge: Option<String>,
    pub bridge_nonce: Option<String>,
    /// The bridge's reference for this transaction (`stateJti` from init, sent back as `state_ref` on browser
    /// callbacks). Absent on entries written before hosts stored it; those still complete by the raw `state`.
    #[serde(default)]
    pub bridge_state_ref: Option<String>,
    #[serde(default)]
    pub committed_ack: Option<PendingOAuthAck>,
    pub expires_at_ms: u64,
}

impl std::fmt::Debug for PendingChannelOAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "PendingChannelOAuth({:?}, {})",
            self.platform, self.connection_id
        )
    }
}

/// Bounded pending OAuth/deep-link state store (max 16 entries, 10-min TTL, optional atomic disk persistence).
pub struct PendingChannelOAuthStore {
    entries: Mutex<VecDeque<PendingChannelOAuth>>,
    persist_path: Option<PathBuf>,
    rng: SystemRandom,
    max_entries: usize,
    ttl_ms: u64,
}

impl Default for PendingChannelOAuthStore {
    fn default() -> Self {
        Self::new(MAX_PENDING_CHANNEL_OAUTH, PENDING_CHANNEL_OAUTH_TTL_MS)
    }
}

impl PendingChannelOAuthStore {
    pub fn new(max_entries: usize, ttl_ms: u64) -> Self {
        Self {
            entries: Mutex::new(VecDeque::new()),
            persist_path: None,
            rng: SystemRandom::new(),
            max_entries: max_entries.max(1),
            ttl_ms,
        }
    }

    pub fn open(path: PathBuf) -> Result<Self, BridgeError> {
        let now = now_ms();
        let mut loaded: VecDeque<PendingChannelOAuth> = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| BridgeError::Storage(format!("corrupt pending OAuth store: {e}")))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => VecDeque::new(),
            Err(e) => {
                return Err(BridgeError::Storage(format!(
                    "read pending OAuth store: {e}"
                )));
            }
        };
        let orig_len = loaded.len();
        loaded.retain(|v| v.expires_at_ms > now);
        while loaded.len() > MAX_PENDING_CHANNEL_OAUTH {
            loaded.pop_front();
        }
        if loaded.len() != orig_len {
            Self::persist_to_path(&path, &loaded)?;
        }
        Ok(Self {
            entries: Mutex::new(loaded),
            persist_path: Some(path),
            rng: SystemRandom::new(),
            max_entries: MAX_PENDING_CHANNEL_OAUTH,
            ttl_ms: PENDING_CHANNEL_OAUTH_TTL_MS,
        })
    }

    fn persist_to_path(
        path: &Path,
        entries: &VecDeque<PendingChannelOAuth>,
    ) -> Result<(), BridgeError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| BridgeError::Storage(format!("create pending OAuth dir: {e}")))?;
        }
        let bytes = serde_json::to_vec(entries)
            .map_err(|e| BridgeError::Storage(format!("encode pending OAuth store: {e}")))?;
        let tmp = path.with_extension(format!("tmp.{}", uuid::Uuid::new_v4()));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp)
            .map_err(|e| BridgeError::Storage(format!("create temp pending OAuth store: {e}")))?;
        if let Err(e) = file.write_all(&bytes).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&tmp);
            return Err(BridgeError::Storage(format!(
                "write pending OAuth store: {e}"
            )));
        }
        drop(file);
        // Waits out a reader that holds the store without delete sharing on Windows (#5574,
        // docs/design/windows-landmine-audit.md atomic-rename-loses-to-scanner). A rename that still
        // fails takes its temporary along and leaves the old store in place.
        if let Err(e) = goat2_host_secrets::store::replace_file(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(BridgeError::Storage(format!(
                "rename pending OAuth store: {e}"
            )));
        }
        Ok(())
    }

    fn persist_locked(&self, g: &VecDeque<PendingChannelOAuth>) -> Result<(), BridgeError> {
        let Some(path) = self.persist_path.as_ref() else {
            return Ok(());
        };
        Self::persist_to_path(path, g)
    }

    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    pub fn issue(
        &self,
        platform: ChannelPlatform,
        connection_id: &str,
        target_bot_id: Option<BotId>,
        callback_target: &str,
        with_pkce: bool,
    ) -> Result<PendingChannelOAuth, BridgeError> {
        let (now, state) = (now_ms(), rand_b64(&self.rng)?);
        let code_verifier = with_pkce.then(|| rand_b64(&self.rng)).transpose()?;
        let code_challenge = code_verifier.as_deref().map(pkce_s256_challenge);
        let e = PendingChannelOAuth {
            state,
            platform,
            connection_id: connection_id.into(),
            target_bot_id,
            callback_target: callback_target.into(),
            code_verifier,
            code_challenge,
            bridge_nonce: None,
            bridge_state_ref: None,
            committed_ack: None,
            expires_at_ms: now.saturating_add(self.ttl_ms),
        };
        let mut g = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let mut next = g.clone();
        next.retain(|v| v.expires_at_ms > now);
        while next.len() >= self.max_entries {
            next.pop_front();
        }
        next.push_back(e.clone());
        self.persist_locked(&next)?;
        *g = next;
        Ok(e)
    }

    pub fn attach_bridge_nonce(&self, state: &str, bridge_nonce: &str) -> Result<(), BridgeError> {
        self.update_entry(state, |e| e.bridge_nonce = Some(bridge_nonce.to_owned()))
    }

    /// Records the bridge's `stateJti` so a callback carrying only `state_ref` finds this entry. Persisted before
    /// the caller hands out the authorize URL: a failure here fails the start.
    pub fn attach_bridge_state_ref(&self, state: &str, state_ref: &str) -> Result<(), BridgeError> {
        self.update_entry(state, |e| e.bridge_state_ref = Some(state_ref.to_owned()))
    }

    pub fn mark_committed_ack(&self, state: &str, ack: PendingOAuthAck) -> Result<(), BridgeError> {
        self.update_entry(state, |e| e.committed_ack = Some(ack))
    }

    fn update_entry(
        &self,
        state: &str,
        update: impl FnOnce(&mut PendingChannelOAuth),
    ) -> Result<(), BridgeError> {
        let mut g = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let mut next = g.clone();
        let entry = next
            .iter_mut()
            .find(|e| e.state == state)
            .ok_or(BridgeError::OAuthStateNotFound)?;
        update(entry);
        self.persist_locked(&next)?;
        *g = next;
        Ok(())
    }

    pub fn pending_acks(&self) -> Vec<(String, ChannelPlatform, PendingOAuthAck)> {
        let g = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        g.iter()
            .filter_map(|e| {
                e.committed_ack
                    .clone()
                    .map(|a| (e.state.clone(), e.platform, a))
            })
            .collect()
    }

    pub fn peek(&self, s: &str, exp: ChannelPlatform) -> Result<PendingChannelOAuth, BridgeError> {
        self.peek_matching(|e| e.state == s, exp)
    }

    pub fn peek_by_state_or_nonce(
        &self,
        key: &str,
        exp: ChannelPlatform,
    ) -> Result<PendingChannelOAuth, BridgeError> {
        self.peek_matching(
            |e| e.state == key || e.bridge_nonce.as_deref() == Some(key),
            exp,
        )
    }

    /// Finds the entry the bridge named with `state_ref` (never matches entries without a stored reference).
    pub fn peek_by_bridge_state_ref(
        &self,
        state_ref: &str,
        exp: ChannelPlatform,
    ) -> Result<PendingChannelOAuth, BridgeError> {
        self.peek_matching(|e| e.bridge_state_ref.as_deref() == Some(state_ref), exp)
    }

    fn find_valid_index(
        &self,
        g: &mut VecDeque<PendingChannelOAuth>,
        pred: impl Fn(&PendingChannelOAuth) -> bool,
        exp: ChannelPlatform,
    ) -> Result<usize, BridgeError> {
        let now = now_ms();
        let i = g
            .iter()
            .position(pred)
            .ok_or(BridgeError::OAuthStateNotFound)?;
        if g[i].expires_at_ms <= now {
            let mut next = g.clone();
            next.remove(i);
            let _ = self.persist_locked(&next);
            *g = next;
            return Err(BridgeError::OAuthStateExpired);
        }
        if g[i].platform != exp {
            return Err(BridgeError::OAuthPlatformMismatch);
        }
        Ok(i)
    }

    fn peek_matching(
        &self,
        pred: impl Fn(&PendingChannelOAuth) -> bool,
        exp: ChannelPlatform,
    ) -> Result<PendingChannelOAuth, BridgeError> {
        let mut g = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let i = self.find_valid_index(&mut g, pred, exp)?;
        Ok(g[i].clone())
    }

    pub fn remove_by_state(&self, state: &str) -> Result<(), BridgeError> {
        let mut g = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(i) = g.iter().position(|e| e.state == state) {
            let mut next = g.clone();
            next.remove(i);
            self.persist_locked(&next)?;
            *g = next;
        }
        Ok(())
    }

    pub fn take(&self, s: &str, exp: ChannelPlatform) -> Result<PendingChannelOAuth, BridgeError> {
        self.take_matching(|e| e.state == s, exp)
    }

    pub fn take_by_state_or_nonce(
        &self,
        key: &str,
        exp: ChannelPlatform,
    ) -> Result<PendingChannelOAuth, BridgeError> {
        self.take_matching(
            |e| e.state == key || e.bridge_nonce.as_deref() == Some(key),
            exp,
        )
    }

    fn take_matching(
        &self,
        pred: impl Fn(&PendingChannelOAuth) -> bool,
        exp: ChannelPlatform,
    ) -> Result<PendingChannelOAuth, BridgeError> {
        let mut g = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let i = self.find_valid_index(&mut g, pred, exp)?;
        let mut next = g.clone();
        let item = next.remove(i).ok_or(BridgeError::OAuthStateNotFound)?;
        self.persist_locked(&next)?;
        *g = next;
        Ok(item)
    }
}
