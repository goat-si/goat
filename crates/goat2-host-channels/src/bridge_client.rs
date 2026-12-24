//! Outbound zero-egress channels bridge HTTP + WebSocket client and bounded pending OAuth store.

use std::collections::VecDeque;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_contracts::{BotId, ChannelOAuthStartResult, ChannelPlatform};
use rand::Rng as _;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::{
    Error as WsErr, Message, client::IntoClientRequest as _, http::HeaderValue,
    protocol::WebSocketConfig,
};

use crate::util::{jstr, now_ms};

pub const DEFAULT_CHANNELS_BRIDGE_URL: &str = "https://channels.trygoat.ai";
pub const CHANNELS_BRIDGE_URL_ENV: &str = "GOAT2_CHANNELS_BRIDGE_URL";
pub const MAX_PENDING_CHANNEL_OAUTH: usize = 16;
pub const PENDING_CHANNEL_OAUTH_TTL_MS: u64 = 10 * 60 * 1000;
pub const BRIDGE_WS_CLOSE_REVOKED: u16 = 4401;
pub const BRIDGE_WS_CLOSE_REVOCATION_SYNC_STALE: u16 = 4503;

#[derive(Debug, Error)]
pub enum BridgeError {
    #[error("invalid bridge configuration: {0}")]
    InvalidConfig(String),
    #[error("invalid bridge request: {0}")]
    InvalidRequest(String),
    #[error("pending OAuth state not found")]
    OAuthStateNotFound,
    #[error("pending OAuth state expired")]
    OAuthStateExpired,
    #[error("pending OAuth platform mismatch")]
    OAuthPlatformMismatch,
    #[error("bridge HTTP error ({status}, {code}): {message}")]
    HttpStatus {
        status: u16,
        code: String,
        message: String,
        retry_after_secs: Option<u64>,
    },
    #[error("bridge transport error: {0}")]
    Transport(String),
    #[error("invalid bridge response: {0}")]
    InvalidResponse(String),
    #[error("random number generation failed")]
    Rng,
    #[error("pending OAuth storage failed: {0}")]
    Storage(String),
}

fn plat_str(p: ChannelPlatform) -> &'static str {
    match p {
        ChannelPlatform::Sidecar => "sidecar",
        ChannelPlatform::Slack => "slack",
        ChannelPlatform::Discord => "discord",
        ChannelPlatform::Telegram => "telegram",
    }
}
fn jreq(v: &Value, k: &str) -> Result<String, BridgeError> {
    jstr(v, k).ok_or_else(|| BridgeError::InvalidResponse(format!("missing {k}")))
}
fn jexp_ms(v: &Value) -> Result<u64, BridgeError> {
    let ms = v.get("expiresAtMs").and_then(Value::as_u64);
    let sec = v.get("expiresAt").and_then(Value::as_u64).map(|s| s * 1000);
    ms.or(sec)
        .ok_or_else(|| BridgeError::InvalidResponse("missing expiresAt".into()))
}
fn sanitize(raw: &str, secrets: &[&str]) -> String {
    let r = goat2_secret_redaction::replacement();
    goat2_secret_redaction::redact_text(&goat2_secret_redaction::redact_exact_needles(
        raw, secrets, r,
    ))
}
pub fn pkce_s256_challenge(code_verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()))
}
fn rand_b64(rng: &SystemRandom) -> Result<String, BridgeError> {
    let mut b = [0u8; 32];
    rng.fill(&mut b).map_err(|_| BridgeError::Rng)?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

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
    fn peek_matching(
        &self,
        pred: impl Fn(&PendingChannelOAuth) -> bool,
        exp: ChannelPlatform,
    ) -> Result<PendingChannelOAuth, BridgeError> {
        let now = now_ms();
        let mut g = self.entries.lock().unwrap_or_else(|p| p.into_inner());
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
        let now = now_ms();
        let mut g = self.entries.lock().unwrap_or_else(|p| p.into_inner());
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
        let mut next = g.clone();
        let item = next.remove(i).ok_or(BridgeError::OAuthStateNotFound)?;
        self.persist_locked(&next)?;
        *g = next;
        Ok(item)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeClientConfig {
    pub http_base_url: String,
    pub ws_url: String,
}
impl BridgeClientConfig {
    pub fn from_env() -> Result<Self, BridgeError> {
        let raw = std::env::var(CHANNELS_BRIDGE_URL_ENV)
            .ok()
            .filter(|s| !s.trim().is_empty());
        Self::from_base_url(raw.as_deref().unwrap_or(DEFAULT_CHANNELS_BRIDGE_URL))
    }
    pub fn from_base_url(raw: &str) -> Result<Self, BridgeError> {
        let p = url::Url::parse(raw.trim().trim_end_matches('/'))
            .map_err(|e| BridgeError::InvalidConfig(e.to_string()))?;
        let bad = !p.username().is_empty()
            || p.password().is_some()
            || p.query().is_some()
            || p.fragment().is_some();
        let ce = |m: &str| BridgeError::InvalidConfig(m.into());
        if bad {
            return Err(ce("URL cannot contain userinfo/query/fragment"));
        }
        let host = p.host_str().ok_or_else(|| ce("missing host"))?;
        let local = matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]");
        let ws = match (p.scheme(), local) {
            ("https", _) => "wss",
            ("http", true) => "ws",
            _ => return Err(ce("non-loopback URL must use https")),
        };
        let port = p.port().map(|n| format!(":{n}")).unwrap_or_default();
        let h = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.into()
        };
        let http_base_url = p.as_str().trim_end_matches('/').into();
        let ws_url = format!(
            "{ws}://{h}{port}{}/v1/host/connect",
            p.path().trim_end_matches('/')
        );
        Ok(Self {
            http_base_url,
            ws_url,
        })
    }
}

#[derive(Clone)]
pub enum RedeemedOAuthGrant {
    Slack {
        connection_id: String,
        team_id: String,
        team_name: Option<String>,
        bot_user_id: Option<String>,
        authed_user_id: Option<String>,
        bot_token: String,
        refresh_token: Option<String>,
        expires_at_ms: Option<u64>,
        scopes: Vec<String>,
        binding_version: Option<u64>,
    },
    Discord {
        connection_id: String,
        guild_id: String,
        guild_name: Option<String>,
        bot_handle: Option<String>,
        bot_user_id: Option<String>,
        authed_user_id: Option<String>,
        authed_username: Option<String>,
        binding_version: Option<u64>,
    },
    Telegram {
        connection_id: String,
        chat_id: String,
        telegram_user_id: Option<String>,
        chat_title: Option<String>,
        bot_id: Option<String>,
        bot_username: Option<String>,
        binding_version: Option<u64>,
    },
}
impl std::fmt::Debug for RedeemedOAuthGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Slack {
                connection_id,
                team_id,
                ..
            } => write!(f, "Slack({connection_id}, {team_id})"),
            Self::Discord {
                connection_id,
                guild_id,
                ..
            } => write!(f, "Discord({connection_id}, {guild_id})"),
            Self::Telegram {
                connection_id,
                chat_id,
                ..
            } => write!(f, "Telegram({connection_id}, {chat_id})"),
        }
    }
}

#[derive(Clone)]
pub struct BridgeHttpClient {
    config: BridgeClientConfig,
    http: reqwest::Client,
}
impl BridgeHttpClient {
    pub fn new(config: BridgeClientConfig) -> Result<Self, BridgeError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| BridgeError::Transport(e.to_string()))?;
        Ok(Self { config, http })
    }
    pub fn config(&self) -> &BridgeClientConfig {
        &self.config
    }
    async fn post(
        &self,
        path: &str,
        jwt: &str,
        node: &str,
        body: Value,
    ) -> Result<Value, BridgeError> {
        self.post_with_secrets(path, jwt, node, body, &[]).await
    }
    async fn post_with_secrets(
        &self,
        path: &str,
        jwt: &str,
        node: &str,
        body: Value,
        extra_secrets: &[&str],
    ) -> Result<Value, BridgeError> {
        if jwt.trim().is_empty() || node.trim().is_empty() {
            return Err(BridgeError::InvalidRequest(
                "jwt and node_id required".into(),
            ));
        }
        let mut secrets = Vec::with_capacity(extra_secrets.len() + 1);
        secrets.push(jwt);
        for s in extra_secrets {
            if !s.is_empty() {
                secrets.push(*s);
            }
        }
        let xerr = |e: reqwest::Error| {
            // reqwest names the cause only in its source, and [never_sent] reads the text.
            let kind = if e.is_connect() {
                "connect error: "
            } else {
                ""
            };
            BridgeError::Transport(sanitize(&format!("{kind}{e}"), &secrets))
        };
        let url = format!("{}{path}", self.config.http_base_url);
        let resp = self
            .http
            .post(url)
            .header(AUTHORIZATION, format!("Bearer {jwt}"))
            .header("x-goat-node-id", node)
            .header(CONTENT_TYPE, "application/json")
            .json(&body)
            .send()
            .await
            .map_err(xerr)?;
        let status = resp.status();
        let header_retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|&s| s > 0);
        let text = resp.text().await.map_err(xerr)?;
        let p: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(p);
        }
        let mut code = jstr(&p, "error").unwrap_or_else(|| "bridge_http_error".into());
        if code == "discord_upstream_error"
            && let Some(uc) = p.get("upstreamCode").and_then(Value::as_u64)
        {
            code = format!("discord_upstream_{uc}");
        }
        let msg = jstr(&p, "message")
            .or_else(|| jstr(&p, "detail"))
            .unwrap_or(text);
        let retry_after_secs = p
            .get("retryAfterSecs")
            .and_then(Value::as_u64)
            .filter(|&s| s > 0)
            .or(header_retry_after);
        Err(BridgeError::HttpStatus {
            status: status.as_u16(),
            code: sanitize(&code, &secrets),
            message: sanitize(&msg, &secrets),
            retry_after_secs,
        })
    }
    #[allow(clippy::too_many_arguments)] // -- OAuth init requires explicit auth, node, platform, connection, state, callback and PKCE fields
    pub async fn init_oauth(
        &self,
        jwt: &str,
        node: &str,
        plat: ChannelPlatform,
        conn: &str,
        state: &str,
        cb: &str,
        ch: Option<&str>,
    ) -> Result<BridgeOAuthInit, BridgeError> {
        let path = match plat {
            ChannelPlatform::Sidecar => {
                return Err(BridgeError::InvalidRequest(
                    "Sidecar slots never use the channels bridge".into(),
                ));
            }
            ChannelPlatform::Slack => "/v1/channels/slack/oauth/init",
            ChannelPlatform::Discord => "/v1/channels/discord/oauth/init",
            ChannelPlatform::Telegram => {
                return Err(BridgeError::InvalidRequest("Telegram uses deeplink".into()));
            }
        };
        let mut body = json!({ "connectionId": conn, "hostState": state, "callbackTarget": cb });
        if let Some(c) = ch {
            body["codeChallenge"] = json!(c);
            body["codeChallengeMethod"] = json!("S256");
        }
        let r = self.post(path, jwt, node, body).await?;
        let authorize_url = jreq(&r, "authorizeUrl")?;
        Ok(BridgeOAuthInit {
            start: ChannelOAuthStartResult {
                authorize_url,
                state: state.into(),
                expires_at_ms: jexp_ms(&r)?,
                deep_link_bot_handle: None,
                manual_handoff_supported: true,
            },
            state_ref: jstr(&r, "stateJti"),
        })
    }
    pub async fn redeem_oauth(
        &self,
        jwt: &str,
        node: &str,
        plat: ChannelPlatform,
        code: &str,
        state: &str,
        verifier: Option<&str>,
    ) -> Result<RedeemedOAuthGrant, BridgeError> {
        let mut body =
            json!({ "platform": plat_str(plat), "handoffCode": code, "hostState": state });
        if let Some(v) = verifier {
            body["codeVerifier"] = json!(v);
        }
        let resp = self
            .post("/v1/channels/oauth/redeem", jwt, node, body)
            .await?;
        let h = resp.get("handoff").unwrap_or(&resp);
        if jstr(h, "platform").as_deref() != Some(plat_str(plat)) {
            return Err(BridgeError::InvalidResponse(
                "redeem platform mismatch".into(),
            ));
        }
        let (conn, bv) = (
            jstr(h, "connectionId").unwrap_or_default(),
            h.get("bindingVersion").and_then(Value::as_u64),
        );
        match plat {
            ChannelPlatform::Sidecar => Err(BridgeError::InvalidRequest(
                "Sidecar slots never use the channels bridge".into(),
            )),
            ChannelPlatform::Slack => {
                let exp_in = h
                    .get("expiresIn")
                    .and_then(Value::as_u64)
                    .map(|s| now_ms().saturating_add(s * 1000));
                let expires_at_ms = h.get("expiresAtMs").and_then(Value::as_u64).or(exp_in);
                let scopes = jstr(h, "scope")
                    .unwrap_or_default()
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                let authed_user_id = jstr(h, "authedUserId")
                    .or_else(|| jstr(h, "authed_user_id"))
                    .or_else(|| jstr(h, "slackUserId"))
                    .or_else(|| jstr(h, "installerUserId"))
                    .or_else(|| jstr(h, "linkedExternalUserId"))
                    .or_else(|| jstr(h, "externalUserId"))
                    .or_else(|| h.get("authedUser").and_then(|u| jstr(u, "id")))
                    .or_else(|| h.get("authed_user").and_then(|u| jstr(u, "id")));
                Ok(RedeemedOAuthGrant::Slack {
                    connection_id: conn,
                    team_id: jreq(h, "teamId")?,
                    team_name: jstr(h, "teamName"),
                    bot_user_id: jstr(h, "botUserId").or_else(|| jstr(h, "bot_user_id")),
                    authed_user_id,
                    bot_token: jreq(h, "botToken")?,
                    refresh_token: jstr(h, "refreshToken"),
                    expires_at_ms,
                    scopes,
                    binding_version: bv,
                })
            }
            ChannelPlatform::Discord => Ok(RedeemedOAuthGrant::Discord {
                connection_id: conn,
                guild_id: jreq(h, "guildId")?,
                guild_name: jstr(h, "guildName"),
                bot_handle: jstr(h, "botHandle"),
                bot_user_id: jstr(h, "botUserId"),
                authed_user_id: jstr(h, "authedUserId"),
                authed_username: jstr(h, "authedUsername"),
                binding_version: bv,
            }),
            ChannelPlatform::Telegram => {
                let id_str = |k: &str| {
                    jstr(h, k).or_else(|| h.get(k).and_then(Value::as_i64).map(|n| n.to_string()))
                };
                let chat_id = id_str("chatId")
                    .or_else(|| id_str("externalScopeId"))
                    .ok_or_else(|| BridgeError::InvalidResponse("missing chatId".into()))?;
                let telegram_user_id = id_str("telegramUserId")
                    .or_else(|| id_str("externalUserId"))
                    .or_else(|| id_str("userId"));
                Ok(RedeemedOAuthGrant::Telegram {
                    connection_id: conn,
                    chat_id,
                    telegram_user_id,
                    chat_title: jstr(h, "chatTitle"),
                    bot_id: id_str("botId"),
                    bot_username: jstr(h, "botUsername"),
                    binding_version: bv,
                })
            }
        }
    }
    pub async fn ack_oauth(
        &self,
        jwt: &str,
        node: &str,
        plat: ChannelPlatform,
        code: &str,
        state: &str,
    ) -> Result<(), BridgeError> {
        let body = json!({ "platform": plat_str(plat), "handoffCode": code, "hostState": state });
        self.post("/v1/channels/oauth/ack", jwt, node, body)
            .await
            .map(|_| ())
    }
    pub async fn start_telegram_deeplink(
        &self,
        jwt: &str,
        node: &str,
        conn: &str,
        bot: Option<&str>,
    ) -> Result<ChannelOAuthStartResult, BridgeError> {
        let mut body = json!({ "connectionId": conn });
        if let Some(b) = bot.map(str::trim).filter(|s| !s.is_empty()) {
            body["botId"] = json!(b);
        }
        let r = self
            .post("/v1/channels/telegram/deeplink/start", jwt, node, body)
            .await?;
        let url = jreq(&r, "deepLinkUrl")?;
        let handle = url::Url::parse(&url)
            .ok()
            .and_then(|u| u.path_segments()?.next().map(str::to_owned))
            .map(|s| s.trim().trim_start_matches('@').to_owned())
            .filter(|s| !s.is_empty())
            .map(|s| format!("@{s}"));
        Ok(ChannelOAuthStartResult {
            authorize_url: url,
            state: jreq(&r, "nonce")?,
            expires_at_ms: jexp_ms(&r)?,
            deep_link_bot_handle: handle,
            manual_handoff_supported: false,
        })
    }
    pub async fn unbind_scope(
        &self,
        jwt: &str,
        node: &str,
        plat: ChannelPlatform,
        scope: &str,
    ) -> Result<(), BridgeError> {
        self.post(
            "/v1/channels/bindings/unbind",
            jwt,
            node,
            json!({ "platform": plat_str(plat), "externalScopeId": scope }),
        )
        .await
        .map(|_| ())
    }
    pub(crate) async fn managed_tool(
        &self,
        jwt: &str,
        node: &str,
        connection: &goat2_contracts::ChannelConnectionConfig,
        operation: &str,
        args: Value,
    ) -> Result<Value, BridgeError> {
        let path = match connection.platform {
            ChannelPlatform::Sidecar => {
                return Err(BridgeError::InvalidRequest(
                    "Sidecar slots never use the channels bridge".into(),
                ));
            }
            ChannelPlatform::Discord => "/v1/channels/discord/tools",
            ChannelPlatform::Telegram => "/v1/channels/telegram/tools",
            ChannelPlatform::Slack => {
                return Err(BridgeError::InvalidRequest("Wrong platform".into()));
            }
        };
        let scope = connection
            .external_scope_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| BridgeError::InvalidRequest("Missing managed scope".into()))?;
        if !connection.enabled
            || connection.mode != goat2_contracts::ChannelConnectionMode::OAuthManaged
        {
            return Err(BridgeError::InvalidRequest(
                "Inactive managed connection".into(),
            ));
        }
        let body = json!({"connectionId":connection.connection_id,"externalScopeId":scope,"operation":operation,"args":args});
        let mut response = self.post(path, jwt, node, body).await?;
        let result = response
            .get_mut("result")
            .map(Value::take)
            .unwrap_or(Value::Null);
        if result.is_null() || (operation == "verify" && result != true) {
            return Err(BridgeError::InvalidResponse(
                "Missing channel tool result".into(),
            ));
        }
        Ok(result)
    }

    pub async fn send_managed_outbound(
        &self,
        jwt: &str,
        node: &str,
        plat: ChannelPlatform,
        payload: Value,
    ) -> Result<Value, BridgeError> {
        let path = match plat {
            ChannelPlatform::Sidecar => {
                return Err(BridgeError::InvalidRequest(
                    "Sidecar slots never use the channels bridge".into(),
                ));
            }
            ChannelPlatform::Discord => "/v1/channels/discord/send",
            ChannelPlatform::Telegram => "/v1/channels/telegram/send",
            ChannelPlatform::Slack => {
                return Err(BridgeError::InvalidRequest("Slack posts directly".into()));
            }
        };
        let inter_tok = jstr(&payload, "interactionToken");
        let extra: Vec<&str> = inter_tok.as_deref().into_iter().collect();
        self.post_with_secrets(path, jwt, node, payload, &extra)
            .await
    }
}

/// Whether a transport error says that no connection was made, so nothing reached the bridge.
pub(crate) fn never_sent(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") {
        return false;
    }
    lower.contains("connect error")
        || lower.contains("error trying to connect")
        || lower.contains("client error (connect)")
        || lower.contains("connection refused")
        || lower.contains("dns error")
        || lower.contains("failed to lookup address")
}

#[async_trait]
pub trait BridgeJwtProvider: Send + Sync + 'static {
    async fn current_jwt(&self) -> Option<String>;
}

#[async_trait]
pub trait BridgeInboundHandler: Send + Sync + 'static {
    async fn handle_frame(&self, frame: BridgeInboundFrame) -> Result<(), String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeWsState {
    Disconnected,
    Connecting,
    Connected,
    Backoff,
    Revoked,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeWsExit {
    Shutdown,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "frameKind", rename_all = "snake_case")]
pub enum BridgeInboundFrame {
    SlackEvent(Value),
    DiscordInteraction(Value),
    TelegramUpdate(Value),
    TelegramDeeplinkBound {
        connection_id: String,
        chat_id: String,
        bot_id: Option<String>,
        raw: Value,
    },
}

impl BridgeInboundFrame {
    /// A press of Stop. A message is handled until the Hub confirms it, which can take its whole
    /// turn, so the press that ends that turn cannot wait behind it.
    fn is_stop(&self) -> bool {
        match self {
            Self::SlackEvent(v) => matches!(
                v["kind"].as_str(),
                Some("interaction" | "agent_session_stopped")
            ),
            Self::DiscordInteraction(v) | Self::TelegramUpdate(v) => {
                jstr(v, "text").is_some_and(|text| crate::telegram::is_stop_callback_data(&text))
            }
            Self::TelegramDeeplinkBound { .. } => false,
        }
    }
}

type BridgeAck = (Option<String>, Option<String>);
type BridgeWork = (Option<String>, Option<String>, BridgeInboundFrame);

/// Handles its frames one by one, and acknowledges those that were handled.
fn spawn_frame_worker(
    handler: Arc<dyn BridgeInboundHandler>,
    acks: mpsc::UnboundedSender<BridgeAck>,
) -> mpsc::Sender<BridgeWork> {
    let (work_tx, mut work_rx) = mpsc::channel::<BridgeWork>(64);
    tokio::spawn(async move {
        while let Some((dk, did, frame)) = work_rx.recv().await {
            match handler.handle_frame(frame).await {
                Ok(()) => {
                    let _ = acks.send((dk, did));
                }
                Err(err) => {
                    tracing::warn!(error = %sanitize(&err, &[]), "bridge inbound handler failed; skipping ack")
                }
            }
        }
    });
    work_tx
}

fn jwt_exp_secs(jwt: &str) -> Option<u64> {
    serde_json::from_slice::<Value>(&URL_SAFE_NO_PAD.decode(jwt.split('.').nth(1)?).ok()?)
        .ok()?
        .get("exp")?
        .as_u64()
}

pub fn backoff_with_jitter(attempt: u32, base: Duration, max: Duration) -> Duration {
    let ms = base
        .saturating_mul(1u32.checked_shl(attempt.min(16)).unwrap_or(u32::MAX))
        .min(max)
        .as_millis() as u64;
    if ms <= 1 {
        return Duration::from_millis(ms);
    }
    let half = ms / 2;
    Duration::from_millis(half.saturating_add(rand::rng().random_range(0..=half)))
}

fn parse_inbound_frame(v: &Value) -> Option<(Option<String>, Option<String>, BridgeInboundFrame)> {
    use BridgeInboundFrame::*;
    let tg = |o: &Value, k: &str| TelegramDeeplinkBound {
        connection_id: jstr(o, "connectionId").unwrap_or_default(),
        chat_id: jstr(o, k)
            .or_else(|| jstr(o, "externalScopeId"))
            .unwrap_or_default(),
        bot_id: jstr(o, "botId"),
        raw: o.clone(),
    };
    let dk = jstr(v, "dedupKey");
    let did =
        jstr(v, "deliveryId").or_else(|| v.get("event").and_then(|ev| jstr(ev, "deliveryId")));
    match v.get("type")?.as_str()? {
        "inbound_event" => {
            let ev = v.get("event")?;
            let f = match (
                ev.get("platform")?.as_str()?,
                ev.get("kind").and_then(Value::as_str),
            ) {
                ("telegram", Some("telegram_bound")) => tg(ev, "externalScopeId"),
                ("slack", _) => SlackEvent(ev.clone()),
                ("discord", _) => DiscordInteraction(ev.clone()),
                ("telegram", _) => TelegramUpdate(ev.clone()),
                _ => return None,
            };
            Some((jstr(ev, "dedupKey").or(dk), did, f))
        }
        "slack_event" => Some((dk, did, SlackEvent(v.clone()))),
        "discord_interaction" => Some((dk, did, DiscordInteraction(v.clone()))),
        "telegram_update" => Some((dk, did, TelegramUpdate(v.clone()))),
        "telegram_deeplink_bound" => Some((dk, did, tg(v, "chatId"))),
        _ => None,
    }
}

pub struct BridgeWsRunner {
    config: BridgeClientConfig,
    node_id: String,
    jwt_provider: Arc<dyn BridgeJwtProvider>,
    handler: Arc<dyn BridgeInboundHandler>,
    state_tx: watch::Sender<BridgeWsState>,
    ping_interval: Duration,
    backoff_base: Duration,
    backoff_max: Duration,
    lead_secs: u64,
}

impl BridgeWsRunner {
    pub fn new(
        config: BridgeClientConfig,
        node_id: impl Into<String>,
        jwt_provider: Arc<dyn BridgeJwtProvider>,
        handler: Arc<dyn BridgeInboundHandler>,
    ) -> (Self, watch::Receiver<BridgeWsState>) {
        let (state_tx, state_rx) = watch::channel(BridgeWsState::Disconnected);
        let me = Self {
            config,
            node_id: node_id.into(),
            jwt_provider,
            handler,
            state_tx,
            ping_interval: Duration::from_secs(25),
            backoff_base: Duration::from_millis(500),
            backoff_max: Duration::from_secs(60),
            lead_secs: 60,
        };
        (me, state_rx)
    }

    pub async fn run(&self, mut rx: watch::Receiver<bool>) -> BridgeWsExit {
        let (mut attempt, max) = (0u32, Some(512 * 1024));
        let cfg = WebSocketConfig::default()
            .max_message_size(max)
            .max_frame_size(max);
        loop {
            if *rx.borrow() {
                let _ = self.state_tx.send(BridgeWsState::Disconnected);
                return BridgeWsExit::Shutdown;
            }
            let _ = self.state_tx.send(BridgeWsState::Connecting);
            if let Err(exit) = self.step(&mut rx, &mut attempt, cfg).await {
                let st = if exit == BridgeWsExit::Revoked {
                    BridgeWsState::Revoked
                } else {
                    BridgeWsState::Disconnected
                };
                let _ = self.state_tx.send(st);
                return exit;
            }
            let _ = self.state_tx.send(BridgeWsState::Backoff);
            let delay = backoff_with_jitter(attempt, self.backoff_base, self.backoff_max);
            attempt = attempt.saturating_add(1);
            let res = tokio::time::timeout(delay, rx.changed()).await;
            if *rx.borrow() || matches!(res, Ok(Err(_))) {
                let _ = self.state_tx.send(BridgeWsState::Disconnected);
                return BridgeWsExit::Shutdown;
            }
        }
    }

    async fn step(
        &self,
        rx: &mut watch::Receiver<bool>,
        attempt: &mut u32,
        cfg: WebSocketConfig,
    ) -> Result<(), BridgeWsExit> {
        use BridgeWsExit::{Revoked, Shutdown};
        let Some(tok) = self.jwt_provider.current_jwt().await else {
            return Ok(());
        };
        let Ok(mut req) = self.config.ws_url.as_str().into_client_request() else {
            return Err(Shutdown);
        };
        let Ok(auth) = HeaderValue::from_str(&format!("Bearer {tok}")) else {
            return Err(Revoked);
        };
        req.headers_mut().insert("authorization", auth);
        if let Ok(nid) = HeaderValue::from_str(&self.node_id) {
            req.headers_mut().insert("x-goat-node-id", nid);
        }
        let dial = tokio_tungstenite::connect_async_with_config(req, Some(cfg), false);
        let conn = tokio::select! { biased; r = rx.changed() => return if r.is_err() || *rx.borrow() { Err(Shutdown) } else { Ok(()) }, r = tokio::time::timeout(Duration::from_secs(10), dial) => r };
        match conn {
            Ok(Ok((ws, _))) => {
                *attempt = 0;
                let _ = self.state_tx.send(BridgeWsState::Connected);
                self.serve_session(ws, &tok, rx).await
            }
            Ok(Err(WsErr::Http(r))) if matches!(r.status().as_u16(), 401 | 403) => Err(Revoked),
            _ => Ok(()),
        }
    }

    async fn serve_session<S>(
        &self,
        ws: tokio_tungstenite::WebSocketStream<S>,
        initial_jwt: &str,
        shutdown_rx: &mut watch::Receiver<bool>,
    ) -> Result<(), BridgeWsExit>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (mut sink, mut stream) = ws.split();
        let (mut active_jwt, lead) = (initial_jwt.to_owned(), self.lead_secs);
        let mut refresh_at = jwt_exp_secs(initial_jwt).map(|e| e.saturating_sub(lead));
        let mut ping = tokio::time::interval(self.ping_interval);
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ping.tick().await;
        let (ack_tx, mut ack_rx) = mpsc::unbounded_channel::<BridgeAck>();
        let work_tx = spawn_frame_worker(self.handler.clone(), ack_tx.clone());
        let stop_tx = spawn_frame_worker(self.handler.clone(), ack_tx);
        let msg_json = |v: Value| Message::Text(v.to_string().into());
        loop {
            let wait = refresh_at.map(|t| Duration::from_secs(t.saturating_sub(now_ms() / 1000)));
            tokio::select! {
                biased;
                r = shutdown_rx.changed() => if r.is_err() || *shutdown_rx.borrow() { let _ = sink.send(Message::Close(None)).await; return Err(BridgeWsExit::Shutdown); },
                Some((dk, did)) = ack_rx.recv() => {
                    if let Some(did) = did && sink.send(msg_json(json!({"type":"delivery_ack","deliveryId":did}))).await.is_err() { return Ok(()); }
                    if let Some(dk) = dk && sink.send(msg_json(json!({"type":"ack","dedupKey":dk}))).await.is_err() { return Ok(()); }
                }
                _ = async { match wait { Some(d) => tokio::time::sleep(d).await, None => std::future::pending().await } } => match self.jwt_provider.current_jwt().await {
                    Some(next) if next != active_jwt => {
                        if sink.send(msg_json(json!({"type":"auth_refresh","token":next}))).await.is_err() { return Ok(()); }
                        active_jwt = next;
                        refresh_at = jwt_exp_secs(&active_jwt).map(|e| e.saturating_sub(lead));
                    }
                    _ => refresh_at = Some((now_ms() / 1000).saturating_add(5)),
                },
                _ = ping.tick() => if sink.send(msg_json(json!({"type":"ping"}))).await.is_err() { return Ok(()); },
                next = stream.next() => match next {
                    Some(Ok(Message::Text(t))) => if let Ok(v) = serde_json::from_str::<Value>(t.as_str()) {
                        match v.get("type").and_then(Value::as_str) {
                            Some("connected" | "auth_ok") => if let Some(e) = v.get("expiresAt").and_then(Value::as_u64) { refresh_at = Some(e.saturating_sub(lead)); },
                            _ => if let Some(item) = parse_inbound_frame(&v) {
                                let queue = if item.2.is_stop() { &stop_tx } else { &work_tx };
                                if queue.send(item).await.is_err() { return Err(BridgeWsExit::Shutdown); }
                            }
                        }
                    },
                    Some(Ok(Message::Ping(p))) => if sink.send(Message::Pong(p)).await.is_err() { return Ok(()); },
                    Some(Ok(Message::Close(f))) => return if f.is_some_and(|c| u16::from(c.code) == BRIDGE_WS_CLOSE_REVOKED) { Err(BridgeWsExit::Revoked) } else { Ok(()) },
                    None | Some(Err(_)) => return Ok(()),
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use BridgeError::*;
    use ChannelPlatform::{Discord as D, Slack as S, Telegram as T};
    use axum::extract::ws::{CloseFrame, Message as AxumMsg, WebSocketUpgrade};
    use axum::http::{HeaderMap, Uri};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn j(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }
    fn fake_jwt(exp: u64) -> String {
        let b = |s: &str| URL_SAFE_NO_PAD.encode(s);
        format!(
            "{}.{}.sig",
            b(r#"{"alg":"EdDSA"}"#),
            b(&format!(r#"{{"exp":{exp}}}"#))
        )
    }
    async fn spawn(app: Router) -> BridgeClientConfig {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(l, app).await;
        });
        BridgeClientConfig::from_base_url(&format!("http://{addr}")).unwrap()
    }

    #[test]
    fn bridge_state_ref_lookup_survives_restart_and_expires() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending_oauth.json");
        let st = PendingChannelOAuthStore::open(path.clone()).unwrap();
        let p = st.issue(S, "s1", None, "cb", true).unwrap();
        assert!(matches!(
            st.peek_by_bridge_state_ref("jti-a", S),
            Err(OAuthStateNotFound)
        ));
        st.attach_bridge_state_ref(&p.state, "jti-a").unwrap();
        drop(st);
        // A restarted host finds the transaction by the bridge's reference and keeps the raw host state.
        let st = PendingChannelOAuthStore::open(path.clone()).unwrap();
        let found = st.peek_by_bridge_state_ref("jti-a", S).unwrap();
        assert_eq!(found.state, p.state);
        assert!(matches!(
            st.peek_by_bridge_state_ref("jti-a", D),
            Err(OAuthPlatformMismatch)
        ));
        assert!(matches!(
            st.peek_by_bridge_state_ref(&p.state, S),
            Err(OAuthStateNotFound)
        ));

        // A file written before hosts stored the reference still loads; its entries match only by state.
        let mut legacy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        legacy[0]
            .as_object_mut()
            .unwrap()
            .remove("bridge_state_ref");
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let st = PendingChannelOAuthStore::open(path).unwrap();
        assert_eq!(st.peek(&p.state, S).unwrap().bridge_state_ref, None);
        assert!(matches!(
            st.peek_by_bridge_state_ref("jti-a", S),
            Err(OAuthStateNotFound)
        ));

        // An expired entry found by reference is dropped and reported as expired.
        let short = PendingChannelOAuthStore::new(16, 0);
        let e = short.issue(S, "s1", None, "cb", true).unwrap();
        short.attach_bridge_state_ref(&e.state, "jti-b").unwrap();
        assert!(matches!(
            short.peek_by_bridge_state_ref("jti-b", S),
            Err(OAuthStateExpired)
        ));
        assert_eq!(short.len(), 0);
    }

    #[test]
    fn pkce_and_pending_oauth_store() {
        assert_eq!(
            pkce_s256_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let st = PendingChannelOAuthStore::new(16, 600_000);
        let p = st.issue(S, "s1", None, "cb", true).unwrap();
        assert!(
            p.code_challenge.is_some()
                && matches!(st.take(&p.state, D), Err(OAuthPlatformMismatch))
        );
        assert!(
            st.take(&p.state, S).is_ok() && matches!(st.take(&p.state, S), Err(OAuthStateNotFound))
        );
        let z = PendingChannelOAuthStore::new(16, 0);
        let e = z.issue(D, "d1", None, "manual", false).unwrap();
        assert!(matches!(z.take(&e.state, D), Err(OAuthStateExpired)));
        let mut ks = Vec::new();
        for i in 0..18 {
            ks.push(
                st.issue(S, &format!("c{i}"), None, "m", false)
                    .unwrap()
                    .state,
            );
        }
        assert_eq!(
            (
                st.len(),
                st.take(&ks[0], S).is_err(),
                st.take(&ks[17], S).is_ok()
            ),
            (16, true, true)
        );
    }

    /// #5574 (docs/design/windows-landmine-audit.md atomic-rename-loses-to-scanner): a reader that holds the
    /// store open without delete sharing (a scanner or the search indexer reading the value just written)
    /// makes Windows refuse the replace with os error 5 for a moment. A pending OAuth issue waits that reader
    /// out instead of failing at once; a hold that never clears still fails, keeps the old store and its
    /// in-memory entries, and leaves no temporary behind.
    #[cfg(windows)]
    #[test]
    fn pending_oauth_store_waits_out_a_reader_without_delete_sharing() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending_oauth.json");
        let st = PendingChannelOAuthStore::open(path.clone()).unwrap();
        st.issue(S, "s0", None, "cb", false).unwrap();
        // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE.
        let hold = || {
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1 | 2)
                .open(&path)
                .unwrap()
        };
        let reader = hold();
        let watched = dir.path().to_path_buf();
        let release = std::thread::spawn(move || {
            // Hold the store until the write has made its temporary (the replace comes next), and 300 ms more,
            // so the replace meets the reader; give up waiting after 10 s.
            let has_temporary = || {
                std::fs::read_dir(&watched)
                    .unwrap()
                    .flatten()
                    .any(|e| e.file_name().to_string_lossy().contains(".tmp."))
            };
            for _ in 0..2000 {
                if has_temporary() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(300));
            drop(reader);
        });
        let issued = st.issue(S, "s1", None, "cb", true);
        release.join().unwrap();
        let issued = issued.unwrap();
        assert_eq!(
            PendingChannelOAuthStore::open(path.clone()).unwrap().len(),
            2
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        let reader = hold();
        let refused = st.issue(D, "d1", None, "cb", false);
        drop(reader);
        assert!(
            matches!(&refused, Err(Storage(e)) if e.starts_with("rename pending OAuth store")),
            "{refused:?}"
        );
        assert_eq!(st.len(), 2);
        assert_eq!(
            PendingChannelOAuthStore::open(path.clone()).unwrap().len(),
            2
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(st.take(&issued.state, S).is_ok());
    }

    #[tokio::test]
    async fn bridge_http_client_endpoints() {
        async fn h(uri: Uri, hdr: HeaderMap, Json(b): Json<Value>) -> Json<Value> {
            assert_eq!(hdr["authorization"], "Bearer j");
            assert_eq!(hdr["x-goat-node-id"], "n1");
            Json(j(match uri.path() {
                "/v1/channels/slack/oauth/init" => {
                    r#"{"authorizeUrl":"https://slack.com/o","expiresAt":1800000000}"#
                }
                "/v1/channels/oauth/redeem"
                    if b["platform"] == "slack"
                        && b["handoffCode"] == "hs"
                        && b["hostState"] == "host-state-0123456789" =>
                {
                    r#"{"handoff":{"platform":"slack","connectionId":"s1","teamId":"T1","botUserId":"U1BOT","authedUserId":"U1OWNER","botToken":"xoxb-CANARY","expiresIn":60}}"#
                }
                "/v1/channels/oauth/redeem"
                    if b["platform"] == "slack"
                        && b["handoffCode"] == "hs-nested"
                        && b["hostState"] == "host-state-0123456789" =>
                {
                    r#"{"handoff":{"platform":"slack","connectionId":"s1","teamId":"T1","authed_user":{"id":"U2NESTED"},"botToken":"xoxb-CANARY","expiresIn":60}}"#
                }
                "/v1/channels/oauth/redeem"
                    if b["platform"] == "slack"
                        && b["handoffCode"] == "hs-generic"
                        && b["hostState"] == "host-state-0123456789" =>
                {
                    r#"{"handoff":{"platform":"slack","connectionId":"s1","teamId":"T1","userId":"acct_goat_not_slack","botToken":"xoxb-CANARY","expiresIn":60}}"#
                }
                "/v1/channels/oauth/redeem"
                    if b["platform"] == "discord"
                        && b["handoffCode"] == "hd"
                        && b["hostState"] == "host-state-0123456789" =>
                {
                    r#"{"handoff":{"platform":"discord","connectionId":"d1","guildId":"G7"}}"#
                }
                "/v1/channels/oauth/redeem"
                    if b["platform"] == "telegram"
                        && b["handoffCode"] == "ht"
                        && b["hostState"] == "n1" =>
                {
                    r#"{"handoff":{"platform":"telegram","connectionId":"tg-1","chatId":"9988","telegramUserId":"55"}}"#
                }
                "/v1/channels/telegram/deeplink/start" => {
                    r#"{"deepLinkUrl":"https://t.me/GoatDevBot?start=n1","nonce":"n1","expiresAt":1800000000}"#
                }
                "/v1/channels/discord/send" => r#"{"ok":true,"messageId":"m1"}"#,
                _ => r#"{"ok":true}"#,
            }))
        }
        let cfg = spawn(Router::new().fallback(post(h))).await;
        let (c, st) = (BridgeHttpClient::new(cfg).unwrap(), "host-state-0123456789");
        let r0 = c
            .init_oauth("j", "n1", S, "s1", st, "manual", None)
            .await
            .unwrap();
        let sg = c.redeem_oauth("j", "n1", S, "hs", st, None).await.unwrap();
        let dg = c
            .redeem_oauth("j", "n1", D, "hd", st, Some("v1"))
            .await
            .unwrap();
        let tg = c
            .start_telegram_deeplink("j", "n1", "tg-1", Some("g"))
            .await
            .unwrap();
        let tgr = c
            .redeem_oauth("j", "n1", T, "ht", &tg.state, None)
            .await
            .unwrap();
        c.unbind_scope("j", "n1", S, "T1").await.unwrap();
        let out = c
            .send_managed_outbound("j", "n1", D, json!({"c":"hi"}))
            .await
            .unwrap();
        assert!(
            r0.start.authorize_url.contains("slack.com") && !format!("{sg:?}").contains("CANARY")
        );
        assert!(matches!(
            sg,
            RedeemedOAuthGrant::Slack {
                ref team_id,
                ref authed_user_id,
                ..
            } if team_id == "T1" && authed_user_id.as_deref() == Some("U1OWNER")
        ));
        let sg_nested = c
            .redeem_oauth("j", "n1", S, "hs-nested", st, None)
            .await
            .unwrap();
        assert!(matches!(
            sg_nested,
            RedeemedOAuthGrant::Slack {
                ref authed_user_id,
                ..
            } if authed_user_id.as_deref() == Some("U2NESTED")
        ));
        let sg_generic = c
            .redeem_oauth("j", "n1", S, "hs-generic", st, None)
            .await
            .unwrap();
        assert!(matches!(
            sg_generic,
            RedeemedOAuthGrant::Slack {
                authed_user_id: None,
                ..
            }
        ));
        assert!(matches!(dg, RedeemedOAuthGrant::Discord { ref guild_id, .. } if guild_id == "G7"));
        assert!(
            matches!(tgr, RedeemedOAuthGrant::Telegram { ref chat_id, .. } if chat_id == "9988")
        );
        assert_eq!(
            (
                tg.deep_link_bot_handle.as_deref(),
                out["messageId"].as_str()
            ),
            (Some("@GoatDevBot"), Some("m1"))
        );
        assert!(BridgeClientConfig::from_base_url("http://evil.example.com").is_err());
    }

    #[async_trait]
    impl BridgeJwtProvider for Mutex<String> {
        async fn current_jwt(&self) -> Option<String> {
            Some(self.lock().unwrap().clone())
        }
    }

    struct RecordingHandler {
        tx: mpsc::Sender<BridgeInboundFrame>,
        fail_text: Option<&'static str>,
    }
    #[async_trait]
    impl BridgeInboundHandler for RecordingHandler {
        async fn handle_frame(&self, frame: BridgeInboundFrame) -> Result<(), String> {
            if let Some(needle) = self.fail_text
                && let BridgeInboundFrame::SlackEvent(ref v) = frame
                && v["text"] == needle
            {
                return Err("transient delivery error".into());
            }
            let _ = self.tx.send(frame).await;
            Ok(())
        }
    }

    /// Handles a message for as long as its run lasts, until Stop is pressed.
    struct RunUntilStop(tokio::sync::Notify);
    #[async_trait]
    impl BridgeInboundHandler for RunUntilStop {
        async fn handle_frame(&self, frame: BridgeInboundFrame) -> Result<(), String> {
            if frame.is_stop() {
                self.0.notify_one();
            } else {
                self.0.notified().await;
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_stop_press_overtakes_the_message_whose_run_it_ends() {
        for stop in [
            json!({"platform": "slack", "kind": "interaction"}),
            json!({"platform": "discord", "text": "goat:stop:abc"}),
            json!({"platform": "telegram", "text": "goat:stop:abc"}),
        ] {
            let (acks, mut acked) = mpsc::unbounded_channel();
            let app = Router::new().route(
                "/v1/host/connect",
                get(move |ws: WebSocketUpgrade| async move {
                    ws.on_upgrade(|mut s| async move {
                        let mut stop = stop;
                        stop["dedupKey"] = json!("stop");
                        let message =
                            json!({"platform": "slack", "kind": "message", "dedupKey": "message"});
                        for event in [message, stop] {
                            let frame = json!({"type": "inbound_event", "event": event});
                            let _ = s.send(AxumMsg::Text(frame.to_string().into())).await;
                        }
                        while let Some(Ok(AxumMsg::Text(t))) = s.recv().await {
                            let v = j(t.as_str());
                            if v["type"] == "ack" {
                                let _ = acks.send(v["dedupKey"].as_str().unwrap().to_owned());
                            }
                        }
                    })
                }),
            );
            let jwt = Arc::new(Mutex::new(fake_jwt(now_ms() / 1000 + 3600)));
            let handler = Arc::new(RunUntilStop(Default::default()));
            let (stop_tx, stop_rx) = watch::channel(false);
            let (runner, _state) = BridgeWsRunner::new(spawn(app).await, "n1", jwt, handler);
            let running = tokio::spawn(async move { runner.run(stop_rx).await });
            let both = async { [acked.recv().await.unwrap(), acked.recv().await.unwrap()] };
            let mut both = tokio::time::timeout(Duration::from_secs(10), both)
                .await
                .expect("Stop waited behind the message");
            both.sort();
            assert_eq!(both, ["message", "stop"]);
            stop_tx.send(true).unwrap();
            running.await.unwrap();
        }
    }

    #[tokio::test]
    async fn bridge_ws_auth_refresh_delivery_ack_4401_and_4503() {
        let (init_e, ref_e) = (now_ms() / 1000 + 1, now_ms() / 1000 + 3600);
        let (jwt, next) = (Arc::new(Mutex::new(fake_jwt(init_e))), fake_jwt(ref_e));
        let cnt: Arc<[AtomicUsize; 5]> = Arc::default();
        let (jw_s, nx_s, ct_s) = (jwt.clone(), next, cnt.clone());
        let app = Router::new().route("/v1/host/connect", get(move |h: HeaderMap, ws: WebSocketUpgrade| {
            let (n, jw_s, nx_s, ct_s) = (ct_s[0].fetch_add(1, Ordering::SeqCst), jw_s.clone(), nx_s.clone(), ct_s.clone());
            async move {
                assert_eq!(h["x-goat-node-id"], "n1");
                if n == 0 { *jw_s.lock().unwrap() = nx_s; }
                ws.on_upgrade(move |mut s| async move {
                    let close = |code| AxumMsg::Close(Some(CloseFrame { code, reason: "".into() }));
                    let txt = |v: Value| AxumMsg::Text(v.to_string().into());
                    if n != 0 { let _ = s.send(close(BRIDGE_WS_CLOSE_REVOKED)).await; return; }
                    let ev1 = json!({"type":"connected","expiresAt":init_e});
                    let ev2 = j(r#"{"type":"inbound_event","deliveryId":"del-ok-1","event":{"platform":"slack","kind":"message","dedupKey":"dk-1","text":"ok"}}"#);
                    let ev_fail = j(r#"{"type":"inbound_event","deliveryId":"del-fail-1","event":{"platform":"slack","kind":"message","dedupKey":"dk-fail","text":"FAIL_ME"}}"#);
                    let ev3 = j(r#"{"type":"telegram_deeplink_bound","deliveryId":"del-ok-2","connectionId":"tg-1","chatId":"9988"}"#);
                    for ev in [ev1, ev2, ev_fail, ev3] { let _ = s.send(txt(ev)).await; }
                    let mut refreshed = false;
                    while let Some(Ok(AxumMsg::Text(t))) = s.recv().await {
                        let v: Value = serde_json::from_str(t.as_str()).unwrap();
                        if v["type"] == "ack" && v["dedupKey"] == "dk-1" { ct_s[2].fetch_add(1, Ordering::SeqCst); }
                        if v["type"] == "delivery_ack" && matches!(v["deliveryId"].as_str(), Some("del-ok-1" | "del-ok-2")) {
                            ct_s[3].fetch_add(1, Ordering::SeqCst);
                        }
                        if v["type"] == "delivery_ack" && v["deliveryId"] == "del-fail-1" {
                            ct_s[4].fetch_add(1, Ordering::SeqCst);
                        }
                        if v["type"] == "auth_refresh" && !refreshed {
                            refreshed = true;
                            ct_s[1].fetch_add(1, Ordering::SeqCst);
                            let _ = s.send(txt(json!({"type":"auth_ok","expiresAt":ref_e}))).await;
                        }
                        if refreshed && ct_s[2].load(Ordering::SeqCst) >= 1 && ct_s[3].load(Ordering::SeqCst) >= 2 {
                            let _ = s.send(close(BRIDGE_WS_CLOSE_REVOCATION_SYNC_STALE)).await;
                            break;
                        }
                    }
                })
            }
        }));
        let (tx, mut rx) = mpsc::channel(16);
        let (_stx, srx) = watch::channel(false);
        let ms = Duration::from_millis;
        let handler = Arc::new(RecordingHandler {
            tx,
            fail_text: Some("FAIL_ME"),
        });
        let (mut runner, s_rx) = BridgeWsRunner::new(spawn(app).await, "n1", jwt, handler);
        (runner.backoff_base, runner.backoff_max, runner.lead_secs) = (ms(20), ms(50), 5);
        let (exit, st) = (runner.run(srx).await, *s_rx.borrow());
        let ld = |i: usize| cnt[i].load(Ordering::SeqCst);
        let (f1, f2) = (rx.recv().await.unwrap(), rx.recv().await.unwrap());
        assert_eq!((exit, st), (BridgeWsExit::Revoked, BridgeWsState::Revoked));
        assert_eq!([ld(0), ld(1), ld(2), ld(3), ld(4)], [2, 1, 1, 2, 0]);
        assert!(matches!(f1, BridgeInboundFrame::SlackEvent(_)));
        assert!(
            matches!(f2, BridgeInboundFrame::TelegramDeeplinkBound { ref chat_id, .. } if chat_id == "9988")
        );
    }
}
