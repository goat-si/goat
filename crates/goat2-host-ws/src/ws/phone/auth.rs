//! Paired-phone and temporary-web admission, grant resolution, and Axum HTTP auth middleware.

use std::sync::Arc;

use axum::extract::{ConnectInfo, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use goat2_contracts::{PhoneTrustLevel, TEMPORARY_WEB_SESSION_SCOPES};
use goat2_host_mesh::temp_web_sessions::TemporaryWebSessions;
use goat2_mesh::pen::{LiveStream, ServiceClient, ServiceTempWeb};
use serde_json::json;
use tokio::sync::watch;

use crate::phones::Phones;
use crate::ws::peer::{PeerIo, peer_io};

use super::voice::voice_json_error;
use super::{PHONE_OPERATE_SCOPE, PHONE_READ_SCOPE, PHONE_SPEECH_SCOPE, PHONE_WS_PATH};

/// Controls the lifetime of all phone WebSocket streams admitted by one Pen service session.
/// Calling [PhoneGate::close_all] immediately closes every active phone stream (matching
/// `PeerAccess::close_all` for peer streams when a session ends).
#[derive(Clone)]
pub struct PhoneGate {
    pub(super) closed: watch::Sender<bool>,
}

impl PhoneGate {
    pub fn new() -> Self {
        Self {
            closed: watch::channel(false).0,
        }
    }

    pub fn close_all(&self) {
        self.closed.send_replace(true);
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.closed.subscribe()
    }
}

impl Default for PhoneGate {
    fn default() -> Self {
        Self::new()
    }
}

/// Mutually exclusive client identity admitted on the dedicated phone router:
/// either a listed owner phone / same-account OAuth browser (`v: 1`) OR an ephemeral QR-approved
/// temporary web session (`v: 2` `"tempWeb"`). Mutually exclusive by type so temporary web can
/// never downgrade or fall back to `Owner`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneDeliveryClient {
    Client(ServiceClient),
    TemporaryWeb(ServiceTempWeb),
}

impl From<ServiceClient> for PhoneDeliveryClient {
    fn from(c: ServiceClient) -> Self {
        Self::Client(c)
    }
}

impl From<ServiceTempWeb> for PhoneDeliveryClient {
    fn from(t: ServiceTempWeb) -> Self {
        Self::TemporaryWeb(t)
    }
}

impl PhoneDeliveryClient {
    pub(super) fn log_id(&self) -> &str {
        match self {
            Self::Client(c) => &c.id,
            Self::TemporaryWeb(t) => &t.session_id,
        }
    }

    pub(super) fn is_temporary_web(&self) -> bool {
        matches!(self, Self::TemporaryWeb(_))
    }
}

#[derive(Debug, Clone)]
pub(in crate::ws) struct PhoneAddr(pub(in crate::ws) Arc<PhoneDeliveryClient>);

#[derive(Clone)]
pub(in crate::ws) struct PhoneAuth {
    pub(in crate::ws) phones: Arc<Phones>,
    pub(in crate::ws) temp_web: Arc<TemporaryWebSessions>,
    pub(in crate::ws) gate: PhoneGate,
}

/// The listed owner phone [require_owner_phone_account_access] admitted: its phone id, Noise key,
/// and when it was paired here.
#[derive(Debug, Clone)]
pub(crate) struct VerifiedOwnerPhone {
    pub(crate) phone_id: String,
    pub(crate) noise_pub: String,
    pub(crate) paired_at: String,
}

/// Whether a Pen `ServiceFrom::Client` delivery is admitted: either cryptographically verified by
/// local Pen against this mesh's bound account (`account_verified == true`) or listed in [Phones].
pub(super) fn client_admitted(phones: &Phones, client: &ServiceClient) -> bool {
    client.account_verified || phones.lists(&client.id, &client.noise_pub)
}

pub(super) fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

pub(super) fn delivery_admitted(
    phones: &Phones,
    temp_web: &TemporaryWebSessions,
    client: &PhoneDeliveryClient,
    allow_initial_temp_web: bool,
) -> bool {
    match client {
        PhoneDeliveryClient::Client(c) => client_admitted(phones, c),
        PhoneDeliveryClient::TemporaryWeb(t) => {
            if temp_web.is_revoked(&t.session_id) {
                return false;
            }
            let now_ms = now_unix_ms();
            if now_ms >= i64::try_from(t.expires_at_ms).unwrap_or(i64::MAX) {
                return false;
            }
            if allow_initial_temp_web {
                true
            } else {
                temp_web.is_active(&t.session_id, &t.noise_pub)
            }
        }
    }
}

/// The client is still admitted and its Pen service session is still up.
pub(super) fn still_active(
    gate: &watch::Receiver<bool>,
    phones: &Phones,
    temp_web: &TemporaryWebSessions,
    client: &PhoneDeliveryClient,
) -> bool {
    !*gate.borrow() && delivery_admitted(phones, temp_web, client, false)
}

/// Authoritative `HostFrame::PhoneHello.phone_id` (`^[a-z2-7]{26}$`): paired phones already hold a
/// 26-char lowercase base32 id; same-account verified browser clients (`web-acct:<16 hex>`) and
/// temporary web sessions derive a deterministic 26-char lowercase RFC 4648 base32 id from their
/// 32-byte Noise static key so `PhoneHello` always conforms to the strict `goat2-contracts` schema.
fn synthetic_base32_id(id: &str, noise_pub: &str) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut seed = [0u8; 16];
    if let Some(key) = goat2_mesh::pen::decode_key32(noise_pub) {
        seed.copy_from_slice(&key[..16]);
    } else {
        for (idx, b) in id.bytes().enumerate() {
            seed[idx % 16] ^= b;
        }
    }
    let mut out = String::with_capacity(26);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for byte in seed {
        acc = (acc << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((acc >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((acc << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
}

pub(super) fn phone_hello_id_for_delivery(client: &PhoneDeliveryClient) -> String {
    match client {
        PhoneDeliveryClient::Client(c) if !c.account_verified => c.id.clone(),
        PhoneDeliveryClient::Client(c) => synthetic_base32_id(&c.id, &c.noise_pub),
        PhoneDeliveryClient::TemporaryWeb(t) => synthetic_base32_id(&t.session_id, &t.noise_pub),
    }
}

/// Authoritative trust level and workspace scopes for an admitted client.
/// - Listed phones receive their `phones.json` grant.
/// - Same-account OAuth browsers receive owner workspace scopes (desktop-only control-plane ops
///   stay blocked).
/// - Temporary web sessions ALWAYS receive strictly read-only `PhoneTrustLevel::TemporaryWeb` +
///   `TEMPORARY_WEB_SESSION_SCOPES` (zero agent execution, zero writes).
pub(super) fn delivery_session_grant(
    phones: &Phones,
    client: &PhoneDeliveryClient,
) -> Option<(PhoneTrustLevel, Vec<String>)> {
    match client {
        PhoneDeliveryClient::Client(c) => {
            if c.account_verified {
                return Some((
                    PhoneTrustLevel::Owner,
                    crate::phones::default_owner_scopes(),
                ));
            }
            phones.session_grant(&c.id, &c.noise_pub)
        }
        PhoneDeliveryClient::TemporaryWeb(_) => Some((
            PhoneTrustLevel::TemporaryWeb,
            TEMPORARY_WEB_SESSION_SCOPES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        )),
    }
}

/// Verifies a Pen `ServiceFrom::Client` delivery against this host's current phone list (or
/// Pen's same-account cryptographic verification). Returns `None` (dropping and closing the stream)
/// if the client is neither account-verified nor listed.
pub fn accept_phone_delivery(
    phones: &Phones,
    client: ServiceClient,
    rest: Vec<u8>,
    stream: LiveStream,
) -> Option<(PeerIo, ServiceClient)> {
    if !client_admitted(phones, &client) {
        tracing::info!(
            phone = %client.id,
            "phone stream refused: not a listed phone"
        );
        return None;
    }
    tracing::info!(
        phone = %client.id,
        account_verified = client.account_verified,
        "phone stream accepted"
    );
    Some((peer_io(rest, stream), client))
}

/// Verifies a Pen `ServiceFrom::TemporaryWeb` (`v: 2` `"tempWeb"`) delivery against durable
/// revocations and expiry before handing it to the phone router.
pub fn accept_temp_web_delivery(
    temp_web: &TemporaryWebSessions,
    client: ServiceTempWeb,
    rest: Vec<u8>,
    stream: LiveStream,
) -> Option<(PeerIo, PhoneDeliveryClient)> {
    let now_ms = now_unix_ms();
    if temp_web.is_revoked(&client.session_id)
        || now_ms >= i64::try_from(client.expires_at_ms).unwrap_or(i64::MAX)
    {
        tracing::info!(
            session = %client.session_id,
            "temporary web stream refused: revoked or expired"
        );
        return None;
    }
    tracing::info!(
        session = %client.session_id,
        origin = %client.origin,
        "temporary web stream accepted"
    );
    Some((
        peer_io(rest, stream),
        PhoneDeliveryClient::TemporaryWeb(client),
    ))
}

pub(super) fn has_phone_scope(phones: &Phones, client: &PhoneDeliveryClient, scope: &str) -> bool {
    delivery_session_grant(phones, client)
        .is_some_and(|(_, scopes)| scopes.iter().any(|s| s == scope))
}

pub(super) fn has_phone_speech_scope(phones: &Phones, client: &PhoneDeliveryClient) -> bool {
    has_phone_scope(phones, client, PHONE_SPEECH_SCOPE)
}

fn phone_addr(req: &axum::extract::Request) -> Option<&Arc<PhoneDeliveryClient>> {
    req.extensions()
        .get::<ConnectInfo<PhoneAddr>>()
        .map(|ConnectInfo(PhoneAddr(client))| client)
}

fn forbidden_scope_response(scope: &str) -> Response {
    crate::account_http::json_response(
        StatusCode::FORBIDDEN,
        json!({
            "error": {
                "code": "forbidden",
                "message": format!("This endpoint requires {scope}.")
            }
        }),
    )
}

pub(super) async fn require_paired_phone(
    State(auth): State<PhoneAuth>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if auth.gate.is_closed() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Some(client) = phone_addr(&req) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let is_ws_upgrade = req.uri().path() == PHONE_WS_PATH;
    if !delivery_admitted(&auth.phones, &auth.temp_web, client, is_ws_upgrade) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}

/// Denies any write/upload HTTP endpoint on `phone_router` for `PhoneDeliveryClient::TemporaryWeb`.
pub(super) async fn forbid_temporary_web(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if phone_addr(&req).is_some_and(|client| client.is_temporary_web()) {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": "temporary_web_forbidden",
                "message": "Temporary web sessions are read-only and cannot upload or mutate host data."
            }),
        );
    }
    next.run(req).await
}

/// Restricts HTTP methods on read-capable sub-routers (`/api/artifacts/*`) to GET/HEAD for
/// `PhoneDeliveryClient::TemporaryWeb`.
pub(super) async fn temporary_web_read_only_http(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if phone_addr(&req).is_some_and(|client| client.is_temporary_web())
        && !matches!(
            *req.method(),
            axum::http::Method::GET | axum::http::Method::HEAD
        )
    {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": "temporary_web_read_only",
                "message": "Temporary web sessions are restricted to read-only GET/HEAD requests."
            }),
        );
    }
    next.run(req).await
}

/// `window.goat.ai` spends the owner's model budget, and its consent and pause are the owner's too:
/// a device that may only read gets no more than the state.
pub(super) async fn require_operate_for_artifact_ai(
    State(auth): State<PhoneAuth>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    use goat2_host_assets::artifact_render::ai::AI_READ_OPS;
    let acts = req
        .uri()
        .path()
        .strip_prefix(goat2_contracts::ARTIFACT_AI_ROUTE)
        .is_some_and(|op| !AI_READ_OPS.contains(&op.trim_start_matches('/')));
    let refused = acts
        && !phone_addr(&req)
            .is_some_and(|client| has_phone_scope(&auth.phones, client, "orchestration:operate"));
    if refused {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({ "code": "forbidden" }),
        );
    }
    next.run(req).await
}

/// Runs after [require_paired_phone] on read-only media-gen and bot-avatar HTTP routes:
/// the client's effective scopes must hold [PHONE_READ_SCOPE], and ephemeral `TemporaryWeb`
/// sessions may never pivot via `?machine=` peer proxying.
pub(super) async fn require_phone_read_scope(
    State(auth): State<PhoneAuth>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let Some(client) = phone_addr(&req) else {
        return forbidden_scope_response(PHONE_READ_SCOPE);
    };
    if !has_phone_scope(&auth.phones, client, PHONE_READ_SCOPE) {
        return forbidden_scope_response(PHONE_READ_SCOPE);
    }
    if client.is_temporary_web()
        && req
            .uri()
            .query()
            .is_some_and(|q| url::form_urlencoded::parse(q.as_bytes()).any(|(k, _)| k == "machine"))
    {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": {
                    "code": "temporary_web_forbidden",
                    "message": "Temporary web sessions cannot proxy requests to peer machines."
                }
            }),
        );
    }
    next.run(req).await
}

/// Runs after [require_paired_phone] on mutating media-gen and bot-avatar HTTP routes:
/// the client's effective scopes must hold [PHONE_OPERATE_SCOPE] (and never `TemporaryWeb`).
pub(super) async fn require_phone_operate_scope(
    State(auth): State<PhoneAuth>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let allowed = phone_addr(&req).is_some_and(|client| {
        !client.is_temporary_web() && has_phone_scope(&auth.phones, client, PHONE_OPERATE_SCOPE)
    });
    if !allowed {
        return forbidden_scope_response(PHONE_OPERATE_SCOPE);
    }
    next.run(req).await
}

/// Runs after [require_paired_phone] on the speech routes: the client's effective scopes (the
/// pairing's live grant, or owner scopes for a same-account client) must hold [PHONE_SPEECH_SCOPE].
pub(super) async fn require_phone_speech_scope(
    State(auth): State<PhoneAuth>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let allowed =
        phone_addr(&req).is_some_and(|client| has_phone_speech_scope(&auth.phones, client));
    if !allowed {
        return voice_json_error(
            StatusCode::FORBIDDEN,
            format!("Voice input requires {PHONE_SPEECH_SCOPE}."),
        );
    }
    next.run(req).await
}

/// Runs after [require_paired_phone] on the owner-paired mobile account management routes
/// (`/api/account/{status,logout,unbind,delete,room-key,qr/*,devices/*,web-sessions*,phone/*}`).
///
/// Uses [Phones::session_grant] directly on `PhoneDeliveryClient::Client` ONLY: unlisted
/// `account_verified` browsers AND `TemporaryWeb` sessions are rejected with 403, and a listed
/// pairing must have `PhoneTrustLevel::Owner` plus both `settings:write` and `orchestration:operate`.
pub(super) async fn require_owner_phone_account_access(
    State(auth): State<PhoneAuth>,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let verified = phone_addr(&req).and_then(|delivery| {
        let PhoneDeliveryClient::Client(client) = delivery.as_ref() else {
            return None;
        };
        let (trust_level, scopes) = auth.phones.session_grant(&client.id, &client.noise_pub)?;
        let owner = trust_level == PhoneTrustLevel::Owner
            && scopes.iter().any(|s| s == "settings:write")
            && scopes.iter().any(|s| s == "orchestration:operate");
        owner.then(|| VerifiedOwnerPhone {
            phone_id: client.id.clone(),
            noise_pub: client.noise_pub.clone(),
            paired_at: auth
                .phones
                .paired_at(&client.id, &client.noise_pub)
                .unwrap_or_default(),
        })
    });
    let Some(verified) = verified else {
        return crate::account_http::json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": "owner_phone_pairing_required",
                "message": "Account management requires a listed owner phone pairing with settings:write and orchestration:operate scopes."
            }),
        );
    };
    req.extensions_mut().insert(verified);
    next.run(req).await
}
