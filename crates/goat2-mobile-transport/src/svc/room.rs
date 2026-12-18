//! The account room (ported from the deleted Go phone client's `account_room.go`; relay `pen/internal/relayserver/accountroom.go`) and the room
//! key it is keyed with (the Go client's `FetchAccountRoomKey`).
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
use crate::svc::pairing::{
    BodyError, CappedIo, SecretString, http1_connect, json_object, read_body_capped,
    to_zeroizing_json_string,
};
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
/// channel's compiled allowlist, always. `allow_loopback_http` admits `http://` loopback relays as well, for tests
/// only; no policy sends a credential to any other origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayCredentialPolicy {
    pub channel: ChannelTag,
    pub allow_loopback_http: bool,
}

impl RelayCredentialPolicy {
    /// The production policy of `channel`: https and the compiled allowlist.
    pub fn production(channel: ChannelTag) -> Self {
        Self {
            channel,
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
            "https" | "wss" => !allowed_relays(
                self.channel,
                &[url.as_str().trim_end_matches('/').to_owned()],
            )
            .is_empty(),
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
        #[derive(Serialize)]
        struct Bridge<'a> {
            status: u16,
            #[serde(rename = "accountId", skip_serializing_if = "str::is_empty")]
            account_id: &'a str,
            #[serde(rename = "meshId", skip_serializing_if = "str::is_empty")]
            mesh_id: &'a str,
            #[serde(rename = "roomKey", skip_serializing_if = "str::is_empty")]
            room_key: &'a str,
            #[serde(rename = "relayUrl", skip_serializing_if = "str::is_empty")]
            relay_url: &'a str,
        }
        to_zeroizing_json_string(&Bridge {
            status: self.status,
            account_id: &self.account_id,
            mesh_id: &self.mesh_id,
            room_key: &self.room_key,
            relay_url: &self.relay_url,
        })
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
/// null or absent, `epoch` positive when present).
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
        room_key: SecretString,
        #[serde(default, rename = "relayUrl")]
        relay_url: Option<String>,
        #[serde(default)]
        epoch: Option<u64>,
    }
    if !json_object(body) {
        return Err(RoomError::MalformedRoomKey);
    }
    let w: Wire = serde_json::from_slice(body).map_err(|_| RoomError::MalformedRoomKey)?;
    if w.epoch == Some(0) {
        return Err(RoomError::MalformedRoomKey);
    }
    Ok(RoomKeyFetch {
        status,
        account_id: w.account_id,
        mesh_id: w.mesh_id,
        room_key: w.room_key.0,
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

// ---- The room WebSocket and the subscription ----

mod subscription;

#[cfg(test)]
use subscription::check_upgrade_answer;
pub use subscription::{AccountRoomListener, AccountRoomSub, NetworkState, RoomTimings};

#[cfg(test)]
mod tests;
