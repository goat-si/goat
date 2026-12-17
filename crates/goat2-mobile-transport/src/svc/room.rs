//! The account room (Go `pen/mobile/account_room.go`, relay `pen/internal/relayserver/accountroom.go`) and the room
//! key it is keyed with (Go `pen/mobile/account_auth.go` `FetchAccountRoomKey`).
//!
//! The room key comes from a paired machine over a listed session, as one bounded HTTP GET on the framed Pen stream
//! (`DATA`/`FIN`/`CREDIT`, which the daemon's delivery requires), in memory only. The room is a relay WebSocket
//! (`/v1/account-room/<accountId>`) where every member publishes AES-256-GCM sealed presence under a key derived
//! from the room key. The WebSocket upgrade is written here on hyper so the entitlement bearer never reaches a log,
//! and the bearer goes only to an approved relay origin ([`RelayCredentialPolicy`]).

use crate::pen::client::{
    CachedHints, PenClientError, PenDialOptions, dial_session, splice_pen_stream,
};
use crate::pen::identity::{PenIdentity, valid_node_id};
use crate::pen::login::valid_account_id;
use crate::pen::pathrace::RelayWinnerCache;
use crate::pen::session::PenSession;
use crate::pen::wire::{ChannelTag, allowed_relays, relay_origin, websocket_url};
use crate::svc::login::{
    HttpsError, connect_origin, host_header, is_loopback_host, request_target,
};
use crate::svc::pairing::{BodyError, CappedIo, http1_connect, read_body_capped};
use aes_gcm::aead::AeadInOut;
use aes_gcm::{Aes256Gcm, KeyInit};
use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use http_body_util::Full;
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use url::Url;
use zeroize::Zeroizing;

/// The room key's length.
pub const ACCOUNT_ROOM_KEY_LEN: usize = 32;
const CHALLENGE_PREFIX: &[u8] = b"pen-account-room-v1";
const TAG_PREFIX: &[u8] = b"pen-account-room-tag-v1\0";
const AEAD_INFO_PREFIX: &[u8] = b"pen-account-room-presence-v1\0";
/// The largest room message (the relay's `accountRoomMessageMax`): no envelope larger than this is sent.
pub const ACCOUNT_ROOM_MAX_MESSAGE: usize = 64 << 10;
/// The largest plaintext sealed (Go `accountRoomMaxPayload - 32`).
pub const ACCOUNT_ROOM_MAX_PLAINTEXT: usize = ACCOUNT_ROOM_MAX_MESSAGE - 32;
/// The WebSocket read limit, set before the first read (Go `SetReadLimit(accountRoomMaxPayload + 64)`).
pub const ACCOUNT_ROOM_READ_LIMIT: usize = ACCOUNT_ROOM_MAX_MESSAGE + 64;
/// Early presence frames buffered before the ready pong (#6232: the relay replays up to 256 cached frames).
pub const ACCOUNT_ROOM_MAX_EARLY_FRAMES: usize = 256;
/// Early presence bytes buffered before the ready pong.
pub const ACCOUNT_ROOM_MAX_EARLY_BYTES: usize = 512 << 10;
/// The most nodes a presence snapshot keeps.
pub const ACCOUNT_ROOM_MAX_PRESENCE: usize = 512;
/// The whole room key response, head and body (Go `maxRespBytes`).
pub const ROOM_KEY_MAX_RESPONSE_BYTES: usize = 8192;
/// The bound of a room key fetch when the caller gives none (Go: 10 s).
pub const DEFAULT_ROOM_KEY_TIMEOUT: Duration = Duration::from_secs(10);
const AES_GCM_NONCE: usize = 12;
const AES_GCM_TAG: usize = 16;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Error)]
pub enum RoomError {
    #[error("account room: invalid account id")]
    InvalidAccountId,
    #[error("account room: room key must be 32 bytes")]
    InvalidRoomKey,
    #[error("account room: invalid relay url")]
    InvalidRelayUrl,
    #[error("account room: the relay is not an approved origin for the entitlement")]
    OriginNotApproved,
    #[error("account room: invalid node id")]
    InvalidNodeId,
    #[error("account room: malformed account room envelope")]
    MalformedEnvelope,
    #[error("account room: account room decryption failed")]
    DecryptFailed,
    #[error("account room: payload too large")]
    PayloadTooLarge,
    #[error("account room: malformed presence payload")]
    MalformedPresence,
    #[error("account room: unknown presence message type")]
    UnknownPresenceType,
    #[error("account room: subscription stopped")]
    Stopped,
    #[error("account room: account room not connected")]
    NotConnected,
    #[error("account room: websocket upgrade refused: {0}")]
    Upgrade(&'static str),
    #[error("account room: malformed account room challenge")]
    MalformedChallenge,
    #[error("account room: early frame buffer limit exceeded")]
    EarlyFramesExceeded,
    #[error("account room: authentication timed out")]
    AuthTimeout,
    #[error("account room: pong timeout")]
    PongTimeout,
    #[error("account room: write timed out")]
    WriteTimeout,
    #[error("account room: connection dropped")]
    Dropped,
    #[error("account room: socket closed")]
    Closed,
    #[error("account room: {0}")]
    Socket(String),
    #[error("account room: {0}")]
    Https(HttpsError),
    #[error("room key: dial failed: {0}")]
    Dial(PenClientError),
    #[error("room key: canceled")]
    Canceled,
    #[error("room key: timed out")]
    Timeout,
    #[error("room key: response too large")]
    TooLarge,
    #[error("room key: {0}")]
    Http(String),
    #[error("room key: malformed room key response")]
    MalformedRoomKey,
}

// ---- Crypto (byte-equal to Go) ----

fn hkdf_sha256_32(ikm: &[u8], salt: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let salt = if salt.is_empty() {
        &[0u8; 32][..]
    } else {
        salt
    };
    let Ok(mut extract) = <HmacSha256 as Mac>::new_from_slice(salt) else {
        unreachable!("HMAC accepts any key length");
    };
    extract.update(ikm);
    let mut prk = Zeroizing::new([0u8; 32]);
    prk.copy_from_slice(&extract.finalize().into_bytes());
    let Ok(mut expand) = <HmacSha256 as Mac>::new_from_slice(prk.as_ref()) else {
        unreachable!("HMAC accepts any key length");
    };
    expand.update(info);
    expand.update(&[1]);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&expand.finalize().into_bytes());
    out
}

fn aead_info(account_id: &str) -> Vec<u8> {
    let mut info = AEAD_INFO_PREFIX.to_vec();
    info.extend_from_slice(account_id.as_bytes());
    info
}

/// The room tag the relay scopes a room by: `SHA-256("pen-account-room-tag-v1\0" || accountId || 0 || roomKey)`.
pub fn room_tag(account_id: &str, room_key: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut h = Sha256::new();
    h.update(TAG_PREFIX);
    h.update(account_id.as_bytes());
    h.update([0u8]);
    h.update(room_key);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&h.finalize());
    out
}

/// The presence key: `HKDF-SHA256(ikm = roomKey, salt = accountId, info = "pen-account-room-presence-v1\0" ||
/// accountId, L = 32)`.
pub fn room_enc_key(account_id: &str, room_key: &[u8]) -> Zeroizing<[u8; 32]> {
    hkdf_sha256_32(room_key, account_id.as_bytes(), &aead_info(account_id))
}

/// The bytes a member signs to join: `"pen-account-room-v1" || origin || 0 || accountId || 0 || challenge`.
pub fn challenge_message(origin: &str, account_id: &str, challenge: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(
        CHALLENGE_PREFIX.len() + origin.len() + account_id.len() + 2 + challenge.len(),
    );
    m.extend_from_slice(CHALLENGE_PREFIX);
    m.extend_from_slice(origin.as_bytes());
    m.push(0);
    m.extend_from_slice(account_id.as_bytes());
    m.push(0);
    m.extend_from_slice(challenge);
    m
}

/// The 128-byte join answer: `signPub || Ed25519(challenge message) || roomTag`.
pub fn auth_answer(
    identity: &PenIdentity,
    origin: &str,
    account_id: &str,
    challenge: &[u8],
    tag: &[u8; 32],
) -> Vec<u8> {
    let sig = identity
        .sign_ed25519(&challenge_message(origin, account_id, challenge))
        .unwrap_or([0u8; 64]);
    let mut out = Vec::with_capacity(128);
    out.extend_from_slice(identity.sign_pub());
    out.extend_from_slice(&sig);
    out.extend_from_slice(tag);
    out
}

/// One account's presence cipher (the cached AES-256-GCM of #6232; zeroized when dropped).
pub struct RoomCipher {
    account_id: String,
    aead: Aes256Gcm,
}

impl RoomCipher {
    pub fn new(account_id: &str, room_key: &[u8]) -> Result<Self, RoomError> {
        if !valid_account_id(account_id) {
            return Err(RoomError::InvalidAccountId);
        }
        if room_key.len() != ACCOUNT_ROOM_KEY_LEN {
            return Err(RoomError::InvalidRoomKey);
        }
        let key = room_enc_key(account_id, room_key);
        Ok(Self {
            account_id: account_id.to_owned(),
            aead: Aes256Gcm::new((&*key).into()),
        })
    }

    /// Seal `plaintext`: `0x01 || nonce(12) || AES-256-GCM(plaintext, aad = info)` with a random nonce.
    pub fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, RoomError> {
        let mut nonce = [0u8; AES_GCM_NONCE];
        getrandom::fill(&mut nonce).map_err(|_| RoomError::MalformedEnvelope)?;
        self.seal_with_nonce(&nonce, plaintext)
    }

    fn seal_with_nonce(
        &self,
        nonce: &[u8; AES_GCM_NONCE],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, RoomError> {
        let mut buf = Vec::with_capacity(1 + AES_GCM_NONCE + plaintext.len() + AES_GCM_TAG);
        buf.extend_from_slice(plaintext);
        self.aead
            .encrypt_in_place(
                &aes_gcm::Nonce::from(*nonce),
                &aead_info(&self.account_id),
                &mut buf,
            )
            .map_err(|_| RoomError::PayloadTooLarge)?;
        let mut out = Vec::with_capacity(1 + AES_GCM_NONCE + buf.len());
        out.push(1);
        out.extend_from_slice(nonce);
        out.extend_from_slice(&buf);
        Ok(out)
    }

    /// Open an envelope made by [`RoomCipher::seal`] (or Go `EncryptAccountRoomPayload`).
    pub fn open(&self, envelope: &[u8]) -> Result<Zeroizing<Vec<u8>>, RoomError> {
        if envelope.len() < 1 + AES_GCM_NONCE + AES_GCM_TAG || envelope[0] != 1 {
            return Err(RoomError::MalformedEnvelope);
        }
        let mut nonce = [0u8; AES_GCM_NONCE];
        nonce.copy_from_slice(&envelope[1..1 + AES_GCM_NONCE]);
        let mut buf = Zeroizing::new(envelope[1 + AES_GCM_NONCE..].to_vec());
        self.aead
            .decrypt_in_place(
                &aes_gcm::Nonce::from(nonce),
                &aead_info(&self.account_id),
                &mut *buf,
            )
            .map_err(|_| RoomError::DecryptFailed)?;
        Ok(buf)
    }
}

/// Go `EncryptAccountRoomPayload`: seal `plaintext` (at most 64 KiB - 32) for `account_id` under `room_key`.
pub fn encrypt_account_room_payload(
    account_id: &str,
    room_key: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, RoomError> {
    let cipher = RoomCipher::new(account_id, room_key)?;
    if plaintext.len() > ACCOUNT_ROOM_MAX_PLAINTEXT {
        return Err(RoomError::PayloadTooLarge);
    }
    cipher.seal(plaintext)
}

/// Go `DecryptAccountRoomPayload`.
pub fn decrypt_account_room_payload(
    account_id: &str,
    room_key: &[u8],
    envelope: &[u8],
) -> Result<Zeroizing<Vec<u8>>, RoomError> {
    RoomCipher::new(account_id, room_key)?.open(envelope)
}

// ---- Which relays get a credential ----

/// Where a relay credential (the entitlement bearer of the room and of push) may go: an `https` relay on the
/// channel's compiled allowlist. `allow_loopback_http` admits `http://` loopback relays as well, for tests only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayCredentialPolicy {
    pub channel: ChannelTag,
    pub enforce_relay_allowlist: bool,
    pub allow_loopback_http: bool,
}

impl RelayCredentialPolicy {
    /// The production policy of `channel`: https and the compiled allowlist.
    pub fn production(channel: ChannelTag) -> Self {
        Self {
            channel,
            enforce_relay_allowlist: true,
            allow_loopback_http: false,
        }
    }

    /// Whether `url` may receive a credential.
    pub fn approves(&self, url: &Url) -> bool {
        if url.host_str().is_none_or(str::is_empty)
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return false;
        }
        match url.scheme() {
            "https" | "wss" => {
                !self.enforce_relay_allowlist
                    || !allowed_relays(
                        self.channel,
                        &[url.as_str().trim_end_matches('/').to_owned()],
                    )
                    .is_empty()
            }
            "http" | "ws" => self.allow_loopback_http && is_loopback_host(url),
            _ => false,
        }
    }
}

/// The relay URL in its http(s) form.
fn relay_http_url(raw: &str) -> Result<Url, RoomError> {
    let mut url = Url::parse(raw.trim()).map_err(|_| RoomError::InvalidRelayUrl)?;
    let scheme = match url.scheme() {
        "https" | "wss" => "https",
        "http" | "ws" => "http",
        _ => return Err(RoomError::InvalidRelayUrl),
    };
    url.set_scheme(scheme)
        .map_err(|_| RoomError::InvalidRelayUrl)?;
    url.set_query(None);
    url.set_fragment(None);
    if url.host_str().is_none_or(str::is_empty)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(RoomError::InvalidRelayUrl);
    }
    Ok(url)
}

// ---- Presence ----

/// One node's presence (Go `NodePresence`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct NodePresence {
    #[serde(rename = "nodeId")]
    pub node_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub online: bool,
    #[serde(rename = "lastSeenMs")]
    pub last_seen_ms: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub relay: String,
    #[serde(rename = "metaJson", skip_serializing_if = "String::is_empty")]
    pub meta_json: String,
}

#[derive(Deserialize)]
struct PresenceWire {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    nodes: Option<Vec<NodePresence>>,
}

#[derive(Serialize)]
struct PresenceOut<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    nodes: Vec<NodePresence>,
}

/// The presence of one room (Go `AccountRoomSub.presence`).
#[derive(Debug, Default, Clone)]
pub struct PresenceBook {
    nodes: HashMap<String, NodePresence>,
}

/// Go `insertBoundedPresence`: a newer entry replaces an older one of the same node; a new node past `limit`
/// evicts the oldest (ties: the smallest id) unless it is itself older.
fn insert_bounded(dst: &mut HashMap<String, NodePresence>, n: NodePresence, limit: usize) {
    if n.node_id.is_empty() || limit == 0 {
        return;
    }
    if let Some(cur) = dst.get(&n.node_id) {
        if cur.last_seen_ms > n.last_seen_ms {
            return;
        }
        dst.insert(n.node_id.clone(), n);
        return;
    }
    if dst.len() >= limit {
        let oldest = dst
            .iter()
            .min_by(|(ia, a), (ib, b)| a.last_seen_ms.cmp(&b.last_seen_ms).then_with(|| ia.cmp(ib)))
            .map(|(id, p)| (id.clone(), p.last_seen_ms));
        let Some((oldest_id, oldest_seen)) = oldest else {
            return;
        };
        if n.last_seen_ms < oldest_seen || (n.last_seen_ms == oldest_seen && n.node_id <= oldest_id)
        {
            return;
        }
        dst.remove(&oldest_id);
    }
    dst.insert(n.node_id.clone(), n);
}

impl PresenceBook {
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
    }

    /// Apply one decrypted presence message: a `snapshot` replaces the book (keeping a fresher local entry for a
    /// node it still names), a `delta` (or no type) merges.
    pub fn apply(&mut self, plaintext: &[u8]) -> Result<(), RoomError> {
        let msg: PresenceWire =
            serde_json::from_slice(plaintext).map_err(|_| RoomError::MalformedPresence)?;
        let nodes = msg.nodes.unwrap_or_default();
        match msg.kind.as_str() {
            "snapshot" => {
                let mut next = HashMap::with_capacity(nodes.len().min(ACCOUNT_ROOM_MAX_PRESENCE));
                for mut n in nodes {
                    if n.node_id.is_empty() {
                        continue;
                    }
                    if let Some(cur) = self.nodes.get(&n.node_id)
                        && cur.last_seen_ms > n.last_seen_ms
                    {
                        n = cur.clone();
                    }
                    insert_bounded(&mut next, n, ACCOUNT_ROOM_MAX_PRESENCE);
                }
                self.nodes = next;
            }
            "delta" | "" => {
                for n in nodes {
                    insert_bounded(&mut self.nodes, n, ACCOUNT_ROOM_MAX_PRESENCE);
                }
            }
            _ => return Err(RoomError::UnknownPresenceType),
        }
        Ok(())
    }

    /// `{"accountId":..,"nodes":[..]}` with the nodes sorted by id.
    pub fn snapshot_json(&self, account_id: &str) -> String {
        let mut nodes: Vec<&NodePresence> = self.nodes.values().collect();
        nodes.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        serde_json::json!({ "accountId": account_id, "nodes": nodes }).to_string()
    }
}

// ---- The room key ----

/// A room key answer, kept in memory only. A non-200 answer keeps only its status.
#[derive(Clone, Default)]
pub struct RoomKeyFetch {
    pub status: u16,
    pub account_id: String,
    pub mesh_id: String,
    pub room_key: Zeroizing<String>,
    pub relay_url: String,
    pub epoch: Option<u64>,
}

impl std::fmt::Debug for RoomKeyFetch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoomKeyFetch")
            .field("status", &self.status)
            .field("account_id", &self.account_id)
            .field("mesh_id", &self.mesh_id)
            .field("relay_url", &self.relay_url)
            .field("epoch", &self.epoch)
            .finish_non_exhaustive()
    }
}

impl RoomKeyFetch {
    /// The bridge JSON (Go `json.Marshal(AccountRoomKeyFetchResult)`: empty strings omitted).
    pub fn to_bridge_json(&self) -> Zeroizing<String> {
        let mut map = serde_json::Map::new();
        map.insert("status".into(), self.status.into());
        for (k, v) in [
            ("accountId", self.account_id.as_str()),
            ("meshId", self.mesh_id.as_str()),
            ("roomKey", self.room_key.as_str()),
            ("relayUrl", self.relay_url.as_str()),
        ] {
            if !v.is_empty() {
                map.insert(k.into(), v.into());
            }
        }
        Zeroizing::new(serde_json::Value::Object(map).to_string())
    }

    /// The 32-byte room key (canonical unpadded base64url).
    pub fn room_key_bytes(&self) -> Result<Zeroizing<[u8; 32]>, RoomError> {
        decode_room_key(&self.room_key)
    }
}

/// Decode a room key text (43 characters of base64url) to its 32 bytes.
pub fn decode_room_key(text: &str) -> Result<Zeroizing<[u8; 32]>, RoomError> {
    let raw = Zeroizing::new(
        crate::pen::identity::decode_b64url(text.trim()).map_err(|_| RoomError::InvalidRoomKey)?,
    );
    if raw.len() != ACCOUNT_ROOM_KEY_LEN {
        return Err(RoomError::InvalidRoomKey);
    }
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&raw);
    Ok(out)
}

/// Parse a room key answer body (the host's `{"accountId","meshId","epoch","roomKey","relayUrl"}`, `relayUrl` may be
/// null or absent).
pub fn parse_room_key_answer(status: u16, body: &[u8]) -> Result<RoomKeyFetch, RoomError> {
    if status != 200 {
        return Ok(RoomKeyFetch {
            status,
            ..Default::default()
        });
    }
    #[derive(Deserialize)]
    struct Wire {
        #[serde(default, rename = "accountId")]
        account_id: String,
        #[serde(default, rename = "meshId")]
        mesh_id: String,
        #[serde(default, rename = "roomKey")]
        room_key: String,
        #[serde(default, rename = "relayUrl")]
        relay_url: Option<String>,
        #[serde(default)]
        epoch: Option<u64>,
    }
    let w: Wire = serde_json::from_slice(body).map_err(|_| RoomError::MalformedRoomKey)?;
    Ok(RoomKeyFetch {
        status,
        account_id: w.account_id,
        mesh_id: w.mesh_id,
        room_key: Zeroizing::new(w.room_key),
        relay_url: w.relay_url.unwrap_or_default(),
        epoch: w.epoch,
    })
}

/// Fetch `GET /api/account/room-key` from `opts.node_id`'s `service` (`goat2` when empty) as a listed client:
/// framed stream, one request with `Connection: close`, at most 8 KiB read in all, the whole fetch bounded by
/// `timeout` (10 s when zero). The key stays in memory and every buffer that held it is zeroized.
// discipline-allow: suppression-reason the fetch takes the dial_session inputs plus its service and bound
#[allow(clippy::too_many_arguments)]
pub async fn fetch_account_room_key(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    cached: &CachedHints,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
    service: &str,
    timeout: Duration,
) -> Result<RoomKeyFetch, RoomError> {
    let timeout = if timeout.is_zero() {
        DEFAULT_ROOM_KEY_TIMEOUT
    } else {
        timeout
    };
    let service = match service.trim() {
        "" => "goat2".to_owned(),
        s => s.to_owned(),
    };
    let session = PenSession::Listed {
        service,
        ask_refusal: true,
    };
    let dial_opts = PenDialOptions {
        timeout,
        ..opts.clone()
    };
    let run = async {
        let dialed = dial_session(
            &dial_opts,
            &session,
            identity,
            winners,
            cached,
            cancel,
            canceled_flag,
        )
        .await
        .map_err(|e| match e {
            PenClientError::Canceled => RoomError::Canceled,
            e => RoomError::Dial(e),
        })?;
        let (io, _closed) = splice_pen_stream(dialed.link, dialed.session);
        room_key_exchange(
            CappedIo::new(io, ROOM_KEY_MAX_RESPONSE_BYTES),
            &opts.node_id,
        )
        .await
    };
    let canceled = cancel.notified();
    tokio::pin!(canceled);
    canceled.as_mut().enable();
    if canceled_flag.load(Ordering::Acquire) {
        return Err(RoomError::Canceled);
    }
    tokio::select! {
        biased;
        () = &mut canceled => Err(RoomError::Canceled),
        r = tokio::time::timeout(timeout, run) => r.unwrap_or(Err(RoomError::Timeout)),
    }
}

/// The room key GET on an open stream (already capped by the caller).
pub(crate) async fn room_key_exchange<T>(io: T, node_id: &str) -> Result<RoomKeyFetch, RoomError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    let mut conn = http1_connect(io, ROOM_KEY_MAX_RESPONSE_BYTES)
        .await
        .map_err(RoomError::Http)?;
    let req = hyper::Request::builder()
        .method(hyper::Method::GET)
        .uri("/api/account/room-key")
        .header(hyper::header::HOST, node_id)
        .header(hyper::header::ACCEPT, "application/json")
        .header(hyper::header::CONNECTION, "close")
        .body(Full::new(Bytes::new()))
        .map_err(|e| RoomError::Http(e.to_string()))?;
    let resp = async {
        conn.sender.ready().await?;
        conn.sender.send_request(req).await
    }
    .await
    .map_err(|e| {
        if is_cap_error(&e) {
            RoomError::TooLarge
        } else {
            RoomError::Http(e.to_string())
        }
    })?;
    let status = resp.status().as_u16();
    let body = read_body_capped(resp.into_body(), ROOM_KEY_MAX_RESPONSE_BYTES)
        .await
        .map_err(|e| match e {
            BodyError::TooLarge => RoomError::TooLarge,
            BodyError::Http(e) if e.contains("exceeds the limit") => RoomError::TooLarge,
            BodyError::Http(e) => RoomError::Http(e),
        })?;
    parse_room_key_answer(status, &body)
}

fn is_cap_error(e: &hyper::Error) -> bool {
    let mut src: Option<&dyn std::error::Error> = Some(e);
    while let Some(s) = src {
        if s.to_string().contains("exceeds the limit") {
            return true;
        }
        src = s.source();
    }
    false
}

// ---- The room WebSocket ----

type RoomSocket = WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;

fn header_has_token(
    headers: &hyper::HeaderMap,
    name: hyper::header::HeaderName,
    token: &str,
) -> bool {
    headers.get_all(name).iter().any(|v| {
        v.to_str()
            .map(|s| s.split(',').any(|t| t.trim().eq_ignore_ascii_case(token)))
            .unwrap_or(false)
    })
}

/// Check a WebSocket upgrade answer: 101, `Upgrade: websocket`, `Connection: upgrade`, the expected
/// `Sec-WebSocket-Accept`, and no extension or subprotocol (none was offered).
pub(crate) fn check_upgrade_answer(
    status: u16,
    headers: &hyper::HeaderMap,
    key: &str,
) -> Result<(), RoomError> {
    if status != 101 {
        return Err(RoomError::Upgrade("status"));
    }
    if !header_has_token(headers, hyper::header::UPGRADE, "websocket") {
        return Err(RoomError::Upgrade("upgrade header"));
    }
    if !header_has_token(headers, hyper::header::CONNECTION, "upgrade") {
        return Err(RoomError::Upgrade("connection header"));
    }
    let accept = headers
        .get(hyper::header::SEC_WEBSOCKET_ACCEPT)
        .and_then(|v| v.to_str().ok())
        .ok_or(RoomError::Upgrade("accept"))?;
    if accept != derive_accept_key(key.as_bytes()) {
        return Err(RoomError::Upgrade("accept"));
    }
    if headers.contains_key(hyper::header::SEC_WEBSOCKET_EXTENSIONS)
        || headers.contains_key(hyper::header::SEC_WEBSOCKET_PROTOCOL)
    {
        return Err(RoomError::Upgrade("unrequested extension or protocol"));
    }
    Ok(())
}

fn room_ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(ACCOUNT_ROOM_READ_LIMIT);
    cfg.max_frame_size = Some(ACCOUNT_ROOM_READ_LIMIT);
    cfg
}

/// Open the room WebSocket at `url` (http(s) form, path included). The request is written by hyper, which logs
/// nothing; the bearer header is marked sensitive.
async fn open_room_socket(
    url: &Url,
    entitlement: Option<&Zeroizing<String>>,
    allow_loopback_http: bool,
) -> Result<RoomSocket, RoomError> {
    let stream = connect_origin(url, allow_loopback_http)
        .await
        .map_err(RoomError::Https)?;
    let (mut sender, conn) = hyper::client::conn::http1::Builder::new()
        .max_buf_size(16 << 10)
        .handshake::<_, Full<Bytes>>(TokioIo::new(stream))
        .await
        .map_err(|e| RoomError::Socket(e.to_string()))?;
    let driver = tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });
    let key = generate_key();
    let mut builder = hyper::Request::builder()
        .method(hyper::Method::GET)
        .uri(request_target(url))
        .header(
            hyper::header::HOST,
            host_header(url).map_err(RoomError::Https)?,
        )
        .header(hyper::header::CONNECTION, "Upgrade")
        .header(hyper::header::UPGRADE, "websocket")
        .header(hyper::header::SEC_WEBSOCKET_VERSION, "13")
        .header(hyper::header::SEC_WEBSOCKET_KEY, key.as_str());
    if let Some(ent) = entitlement {
        let value = Zeroizing::new(format!("Bearer {}", ent.as_str()));
        let mut v = hyper::header::HeaderValue::from_str(&value)
            .map_err(|_| RoomError::OriginNotApproved)?;
        v.set_sensitive(true);
        builder = builder.header(hyper::header::AUTHORIZATION, v);
    }
    let req = builder
        .body(Full::new(Bytes::new()))
        .map_err(|e| RoomError::Socket(e.to_string()))?;
    let result = async {
        sender
            .ready()
            .await
            .map_err(|e| RoomError::Socket(e.to_string()))?;
        let resp = sender
            .send_request(req)
            .await
            .map_err(|e| RoomError::Socket(e.to_string()))?;
        check_upgrade_answer(resp.status().as_u16(), resp.headers(), &key)?;
        let upgraded = hyper::upgrade::on(resp)
            .await
            .map_err(|e| RoomError::Socket(e.to_string()))?;
        Ok(WebSocketStream::from_raw_socket(
            TokioIo::new(upgraded),
            Role::Client,
            Some(room_ws_config()),
        )
        .await)
    }
    .await;
    if result.is_err() {
        driver.abort();
    }
    result
}

// ---- The subscription ----

/// Receives a subscription's presence snapshots, state changes and non-fatal errors, in order, on one task.
/// A listener must return promptly. After [`AccountRoomSub::stop`] it receives only the final "stopped" state.
pub trait AccountRoomListener: Send + Sync + 'static {
    fn on_presence(&self, snapshot_json: String);
    fn on_state(&self, state: String);
    fn on_error(&self, message: String);
}

/// The room's deadlines (defaults: Go's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomTimings {
    /// Connect, upgrade, challenge, answer and the ready pong, together.
    pub auth_timeout: Duration,
    pub ping_every: Duration,
    pub pong_timeout: Duration,
    /// One publish write.
    pub publish_timeout: Duration,
    pub min_backoff: Duration,
    pub max_backoff: Duration,
    /// A connection that lasted longer resets the backoff.
    pub stable_after: Duration,
}

impl Default for RoomTimings {
    fn default() -> Self {
        Self {
            auth_timeout: Duration::from_secs(10),
            ping_every: Duration::from_secs(25),
            pong_timeout: Duration::from_secs(5),
            publish_timeout: Duration::from_secs(5),
            min_backoff: Duration::from_millis(250),
            max_backoff: Duration::from_secs(15),
            stable_after: Duration::from_secs(5),
        }
    }
}

/// The connectivity and lifecycle states (Go `UpdateNetworkState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkState {
    Wifi,
    Cellular,
    Offline,
    Background,
    Foreground,
}

impl NetworkState {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "wifi" => Self::Wifi,
            "cellular" => Self::Cellular,
            "offline" => Self::Offline,
            "background" => Self::Background,
            "foreground" => Self::Foreground,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wifi => "wifi",
            Self::Cellular => "cellular",
            Self::Offline => "offline",
            Self::Background => "background",
            Self::Foreground => "foreground",
        }
    }

    fn paused(self) -> bool {
        matches!(self, Self::Offline | Self::Background)
    }
}

enum RoomEvent {
    State(&'static str),
    Error(String),
    Presence(String),
}

struct Secrets {
    cipher: RoomCipher,
    tag: Zeroizing<[u8; 32]>,
    identity: PenIdentity,
    entitlement: Option<Zeroizing<String>>,
}

struct Outbound {
    frame: Vec<u8>,
    ack: oneshot::Sender<Result<(), RoomError>>,
}

struct State {
    stopped: bool,
    net: NetworkState,
    drop: Option<Arc<Notify>>,
    out: Option<mpsc::Sender<Outbound>>,
    presence: PresenceBook,
    secrets: Option<Secrets>,
}

struct Shared {
    account_id: String,
    url: Url,
    origin: String,
    allow_loopback_http: bool,
    timings: RoomTimings,
    state: Mutex<State>,
    wake: Notify,
    stop: watch::Sender<bool>,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// An account room subscription (Go `AccountRoomSub`): it connects, keeps the room's presence, reconnects with
/// backoff, pauses while offline or in the background, and zeroizes every key it holds when stopped.
pub struct AccountRoomSub {
    shared: Arc<Shared>,
    callbacks: Mutex<Option<tokio::task::JoinHandle<()>>>,
    run: Mutex<Option<tokio::task::AbortHandle>>,
}

impl std::fmt::Debug for AccountRoomSub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountRoomSub")
            .field("account_id", &self.shared.account_id)
            .finish_non_exhaustive()
    }
}

impl AccountRoomSub {
    /// Subscribe to `account_id`'s room on `relay_url` with `room_key` (32 bytes) as `identity`, on `handle`'s
    /// runtime. A non-empty `entitlement` is sent as the bearer and requires `policy` to approve the relay.
    // discipline-allow: suppression-reason the subscription takes Go SubscribeAccountRoomWithEntitlement's arguments plus runtime, policy and timings
    #[allow(clippy::too_many_arguments)]
    pub fn subscribe(
        handle: &tokio::runtime::Handle,
        identity: &PenIdentity,
        account_id: &str,
        room_key: &[u8],
        relay_url: &str,
        entitlement: &str,
        listener: Arc<dyn AccountRoomListener>,
        policy: &RelayCredentialPolicy,
        timings: RoomTimings,
    ) -> Result<Self, RoomError> {
        let cipher = RoomCipher::new(account_id, room_key)?;
        let relay = relay_http_url(relay_url)?;
        websocket_url(relay.as_str(), &format!("/v1/account-room/{account_id}"))
            .map_err(|_| RoomError::InvalidRelayUrl)?;
        let origin = relay_origin(relay.as_str()).map_err(|_| RoomError::InvalidRelayUrl)?;
        let entitlement = match entitlement.trim() {
            "" => None,
            e => {
                if !policy.approves(&relay) {
                    return Err(RoomError::OriginNotApproved);
                }
                Some(Zeroizing::new(e.to_owned()))
            }
        };
        if relay.scheme() == "http" && !(policy.allow_loopback_http && is_loopback_host(&relay)) {
            return Err(RoomError::InvalidRelayUrl);
        }
        let mut url = relay.clone();
        url.set_path(&format!(
            "{}/v1/account-room/{account_id}",
            relay.path().trim_end_matches('/')
        ));
        let identity = PenIdentity::from_seeds(
            *Zeroizing::new(*identity.sign_seed()),
            *Zeroizing::new(*identity.noise_priv()),
        )
        .map_err(|_| RoomError::InvalidRoomKey)?;
        let (stop, stop_rx) = watch::channel(false);
        let shared = Arc::new(Shared {
            account_id: account_id.to_owned(),
            url,
            origin,
            allow_loopback_http: policy.allow_loopback_http,
            timings,
            state: Mutex::new(State {
                stopped: false,
                net: NetworkState::Foreground,
                drop: None,
                out: None,
                presence: PresenceBook::default(),
                secrets: Some(Secrets {
                    cipher,
                    tag: room_tag(account_id, room_key),
                    identity,
                    entitlement,
                }),
            }),
            wake: Notify::new(),
            stop,
        });
        let (events, rx) = mpsc::channel(64);
        let callbacks = handle.spawn(run_callbacks(Arc::clone(&shared), listener, rx));
        let run = handle.spawn(run(Arc::clone(&shared), events, stop_rx));
        Ok(Self {
            shared,
            callbacks: Mutex::new(Some(callbacks)),
            run: Mutex::new(Some(run.abort_handle())),
        })
    }

    /// The last network state applied.
    pub fn network_state(&self) -> NetworkState {
        self.shared.lock().net
    }

    /// Apply a connectivity or lifecycle change: offline and background drop the socket and pause; any other change
    /// of state drops a stale socket and reconnects at once.
    pub fn update_network_state(&self, state: &str) -> Result<(), RoomError> {
        let next =
            NetworkState::parse(state).ok_or(RoomError::Socket("unknown network state".into()))?;
        let drop = {
            let mut st = self.shared.lock();
            if st.stopped {
                return Err(RoomError::Stopped);
            }
            let prev = st.net;
            st.net = next;
            if next.paused() || prev != next {
                st.drop.clone()
            } else {
                None
            }
        };
        if let Some(d) = drop {
            d.notify_one();
        }
        self.shared.wake.notify_one();
        Ok(())
    }

    /// The latest presence snapshot JSON.
    pub fn snapshot_json(&self) -> String {
        self.shared
            .lock()
            .presence
            .snapshot_json(&self.shared.account_id)
    }

    /// Seal a presence delta for `node_id` and send it on the connected socket (bounded by the publish deadline).
    pub async fn publish_presence(
        &self,
        node_id: &str,
        name: &str,
        online: bool,
        relay: &str,
    ) -> Result<(), RoomError> {
        if !valid_node_id(node_id) {
            return Err(RoomError::InvalidNodeId);
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let plain = serde_json::to_vec(&PresenceOut {
            kind: "delta",
            nodes: vec![NodePresence {
                node_id: node_id.to_owned(),
                name: name.to_owned(),
                online,
                last_seen_ms: now_ms,
                relay: relay.to_owned(),
                meta_json: String::new(),
            }],
        })
        .map_err(|_| RoomError::MalformedPresence)?;
        if plain.len() > ACCOUNT_ROOM_MAX_PLAINTEXT {
            return Err(RoomError::PayloadTooLarge);
        }
        let (out, frame) = {
            let st = self.shared.lock();
            if st.stopped {
                return Err(RoomError::Stopped);
            }
            let out = st.out.clone().ok_or(RoomError::NotConnected)?;
            let secrets = st.secrets.as_ref().ok_or(RoomError::Stopped)?;
            (out, secrets.cipher.seal(&plain)?)
        };
        if frame.len() > ACCOUNT_ROOM_MAX_MESSAGE {
            return Err(RoomError::PayloadTooLarge);
        }
        let (ack, done) = oneshot::channel();
        let send = async {
            out.send(Outbound { frame, ack })
                .await
                .map_err(|_| RoomError::NotConnected)?;
            done.await.unwrap_or(Err(RoomError::NotConnected))
        };
        tokio::time::timeout(self.shared.timings.publish_timeout, send)
            .await
            .unwrap_or(Err(RoomError::WriteTimeout))
    }

    /// Stop: close the socket, end the tasks and zeroize the room key, the presence key, the room tag, the signing
    /// key and the entitlement. Safe from any thread and from inside a listener call.
    pub fn stop(&self) {
        let drop = {
            let mut st = self.shared.lock();
            if st.stopped {
                return;
            }
            st.stopped = true;
            st.out = None;
            st.secrets = None;
            st.presence.clear();
            st.drop.take()
        };
        if let Some(d) = drop {
            d.notify_one();
        }
        let _ = self.shared.stop.send(true);
        self.shared.wake.notify_one();
        if let Some(run) = self.run.lock().unwrap_or_else(|e| e.into_inner()).take() {
            run.abort();
        }
    }

    /// Wait until the listener got its final "stopped" state (after [`AccountRoomSub::stop`]).
    pub async fn stopped(&self) {
        let h = self
            .callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = h {
            let _ = h.await;
        }
    }
}

impl Drop for AccountRoomSub {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn run_callbacks(
    shared: Arc<Shared>,
    listener: Arc<dyn AccountRoomListener>,
    mut rx: mpsc::Receiver<RoomEvent>,
) {
    while let Some(ev) = rx.recv().await {
        if shared.lock().stopped {
            continue;
        }
        match ev {
            RoomEvent::State(s) => listener.on_state(s.to_owned()),
            RoomEvent::Error(e) => listener.on_error(e),
            RoomEvent::Presence(p) => listener.on_presence(p),
        }
    }
    listener.on_state("stopped".to_owned());
}

async fn emit(events: &mpsc::Sender<RoomEvent>, ev: RoomEvent) {
    let _ = events.send(ev).await;
}

async fn run(
    shared: Arc<Shared>,
    events: mpsc::Sender<RoomEvent>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let t = shared.timings;
    let mut backoff = t.min_backoff;
    loop {
        let (stopped, net) = {
            let st = shared.lock();
            (st.stopped, st.net)
        };
        if stopped {
            return;
        }
        if net.paused() {
            emit(&events, RoomEvent::State("paused")).await;
            tokio::select! {
                _ = stop_rx.wait_for(|s| *s) => return,
                () = shared.wake.notified() => {
                    backoff = t.min_backoff;
                    continue;
                }
            }
        }
        emit(&events, RoomEvent::State("connecting")).await;
        let started = tokio::time::Instant::now();
        let result = tokio::select! {
            r = run_once(&shared, &events) => r,
            _ = stop_rx.wait_for(|s| *s) => return,
        };
        {
            let st = shared.lock();
            if st.stopped {
                return;
            }
            if st.net.paused() {
                continue;
            }
        }
        emit(&events, RoomEvent::State("disconnected")).await;
        if let Err(e) = result {
            emit(&events, RoomEvent::Error(e.to_string())).await;
        }
        // A pending wake (a network change) reconnects at once.
        let woke = tokio::select! {
            biased;
            () = shared.wake.notified() => true,
            () = std::future::ready(()) => false,
        };
        if woke {
            backoff = t.min_backoff;
            continue;
        }
        if started.elapsed() > t.stable_after {
            backoff = t.min_backoff;
        }
        tokio::select! {
            _ = stop_rx.wait_for(|s| *s) => return,
            () = shared.wake.notified() => backoff = t.min_backoff,
            () = tokio::time::sleep(backoff) => backoff = (backoff * 2).min(t.max_backoff),
        }
    }
}

/// Clears the connection's registration when the connection ends.
struct ActiveGuard<'a> {
    shared: &'a Shared,
    drop: Arc<Notify>,
}

impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        let mut st = self.shared.lock();
        if st.drop.as_ref().is_some_and(|d| Arc::ptr_eq(d, &self.drop)) {
            st.drop = None;
            st.out = None;
        }
    }
}

async fn authenticate(shared: &Shared) -> Result<(RoomSocket, Vec<Vec<u8>>), RoomError> {
    let entitlement = {
        let st = shared.lock();
        let s = st.secrets.as_ref().ok_or(RoomError::Stopped)?;
        s.entitlement.clone()
    };
    let mut ws = open_room_socket(
        &shared.url,
        entitlement.as_ref(),
        shared.allow_loopback_http,
    )
    .await?;
    let challenge = match ws.next().await {
        Some(Ok(Message::Binary(b))) if b.len() == 32 => b,
        Some(Ok(_)) => return Err(RoomError::MalformedChallenge),
        Some(Err(e)) => return Err(RoomError::Socket(e.to_string())),
        None => return Err(RoomError::Closed),
    };
    let answer = {
        let st = shared.lock();
        let s = st.secrets.as_ref().ok_or(RoomError::Stopped)?;
        auth_answer(
            &s.identity,
            &shared.origin,
            &shared.account_id,
            &challenge,
            &s.tag,
        )
    };
    ws.send(Message::Binary(answer.into()))
        .await
        .map_err(|e| RoomError::Socket(e.to_string()))?;
    ws.send(Message::Text("ping".into()))
        .await
        .map_err(|e| RoomError::Socket(e.to_string()))?;
    let mut early: Vec<Vec<u8>> = Vec::new();
    let mut early_bytes = 0usize;
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(t))) if t.as_str() == "pong" => break,
            Some(Ok(Message::Binary(b))) => {
                if early.len() >= ACCOUNT_ROOM_MAX_EARLY_FRAMES
                    || early_bytes + b.len() > ACCOUNT_ROOM_MAX_EARLY_BYTES
                {
                    return Err(RoomError::EarlyFramesExceeded);
                }
                early_bytes += b.len();
                early.push(b.to_vec());
            }
            Some(Ok(Message::Close(_))) | None => return Err(RoomError::Closed),
            Some(Ok(_)) => {}
            Some(Err(e)) => return Err(RoomError::Socket(e.to_string())),
        }
    }
    Ok((ws, early))
}

/// Decrypt and apply one presence frame (no listener call).
fn apply_frame(shared: &Shared, data: &[u8]) -> Result<bool, RoomError> {
    let mut st = shared.lock();
    if st.stopped {
        return Ok(false);
    }
    let plain = st
        .secrets
        .as_ref()
        .ok_or(RoomError::Stopped)?
        .cipher
        .open(data)?;
    st.presence.apply(&plain)?;
    Ok(true)
}

fn snapshot(shared: &Shared) -> Option<String> {
    let st = shared.lock();
    (!st.stopped).then(|| st.presence.snapshot_json(&shared.account_id))
}

async fn run_once(shared: &Shared, events: &mpsc::Sender<RoomEvent>) -> Result<(), RoomError> {
    let dropper = Arc::new(Notify::new());
    {
        let mut st = shared.lock();
        if st.stopped || st.net.paused() {
            return Ok(());
        }
        st.drop = Some(Arc::clone(&dropper));
        st.out = None;
    }
    let _guard = ActiveGuard {
        shared,
        drop: Arc::clone(&dropper),
    };
    let t = shared.timings;
    let (mut ws, early) = tokio::select! {
        r = tokio::time::timeout(t.auth_timeout, authenticate(shared)) => r.unwrap_or(Err(RoomError::AuthTimeout))?,
        () = dropper.notified() => return Err(RoomError::Dropped),
    };
    let (out_tx, mut out_rx) = mpsc::channel::<Outbound>(16);
    {
        let mut st = shared.lock();
        if st.stopped {
            return Ok(());
        }
        st.out = Some(out_tx);
    }
    emit(events, RoomEvent::State("connected")).await;
    let mut replayed = false;
    for frame in &early {
        match apply_frame(shared, frame) {
            Ok(applied) => replayed |= applied,
            Err(e) => emit(events, RoomEvent::Error(e.to_string())).await,
        }
    }
    // One snapshot for the whole replay (#6232), never one per cached frame.
    if replayed && let Some(s) = snapshot(shared) {
        emit(events, RoomEvent::Presence(s)).await;
    }
    drop(early);
    let mut ping =
        tokio::time::interval_at(tokio::time::Instant::now() + t.ping_every, t.ping_every);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut pong_deadline: Option<tokio::time::Instant> = None;
    loop {
        tokio::select! {
            () = dropper.notified() => return Err(RoomError::Dropped),
            Some(out) = out_rx.recv() => {
                let r = tokio::time::timeout(t.publish_timeout, ws.send(Message::Binary(out.frame.into())))
                    .await
                    .unwrap_or(Err(tokio_tungstenite::tungstenite::Error::ConnectionClosed));
                let failed = r.is_err();
                let _ = out.ack.send(r.map_err(|_| RoomError::WriteTimeout));
                if failed {
                    return Err(RoomError::WriteTimeout);
                }
            }
            _ = ping.tick(), if pong_deadline.is_none() => {
                match tokio::time::timeout(t.pong_timeout, ws.send(Message::Text("ping".into()))).await {
                    Ok(Ok(())) => {}
                    _ => return Err(RoomError::WriteTimeout),
                }
                pong_deadline = Some(tokio::time::Instant::now() + t.pong_timeout);
            }
            () = tokio::time::sleep_until(pong_deadline.unwrap_or_else(tokio::time::Instant::now)), if pong_deadline.is_some() => {
                return Err(RoomError::PongTimeout);
            }
            msg = ws.next() => match msg {
                Some(Ok(Message::Text(text))) => {
                    if text.as_str() == "pong" {
                        pong_deadline = None;
                    }
                }
                Some(Ok(Message::Binary(data))) => match apply_frame(shared, &data) {
                    Ok(true) => {
                        if let Some(s) = snapshot(shared) {
                            emit(events, RoomEvent::Presence(s)).await;
                        }
                    }
                    Ok(false) => {}
                    Err(e) => emit(events, RoomEvent::Error(e.to_string())).await,
                },
                Some(Ok(Message::Close(_))) | None => return Err(RoomError::Closed),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(RoomError::Socket(e.to_string())),
            },
        }
    }
}

#[cfg(test)]
mod tests;
