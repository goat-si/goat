//! The pairing handler (R-D phones slice 3b, docs/design/mesh-phones.md item 4): what a phone reaches over a Pen
//! pairing delivery (a service-pair session on this machine's live invite). HTTP/1.1 as v1's phone expects
//! (packages/v1/pen-protocol/src/client/pairingFlow.ts:63-90 @ 916b5ccc1b2, PairResponse):
//!
//! - POST /api/pen/pair {name, platform, appVersion, replacesDeviceId?} answers 202 at once and raises a pairing for
//!   the person at this machine's desktop (phone_pairing, with the six-digit code from the session's sas; the same
//!   function the phone uses). 409 {reason: "expired"} when the invite is no longer this machine's live one.
//! - GET /api/pen/pair/result is held at most 25 s: 200 {deviceId, environmentId, label} once the person accepted,
//!   409 {reason} ("declined", "expired" or "full") once it ended otherwise, 204 when nothing was decided yet.
//!
//! The phone's name and platform are display only (never keyed on). environmentId and label are this machine's
//! device id and name from [phone_machine], the same values the phone router's first frame carries. A separate axum
//! Router fed only pairing deliveries ([serve_pairings]), never mounted on a TCP listener and never reading a token:
//! the Noise session Pen proved is the authority. Nothing here lists a phone: only answer_phone_pairing on the local
//! UI does.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::header::{CACHE_CONTROL, ORIGIN};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use goat2_mesh::pen::ServicePairing;
use serde::Deserialize;
use tokio::sync::{mpsc, watch};

use crate::api::WsHost;
use crate::http_guard::{DESKTOP_RENDERER_ORIGINS, GuardRejection, parse_canonical_origin};
use crate::phones::{Decision, Phones, StartPairingError};
use crate::ws::peer::PeerIo;

pub const PAIR_PATH: &str = "/api/pen/pair";
pub const PAIR_RESULT_PATH: &str = "/api/pen/pair/result";
pub const PAIR_CANCEL_PATH: &str = "/api/pen/pair/cancel";
/// Optional client-requested poll hold bound in milliseconds (clamped to `100ms..=RESULT_HOLD`).
pub const PAIR_HOLD_MS_HEADER: &str = "x-goat-pair-hold-ms";
/// How long GET /api/pen/pair/result is held by default (v1 pairingFlow: "held at most 25 s by the server").
pub const RESULT_HOLD: Duration = Duration::from_secs(25);
const MIN_RESULT_HOLD: Duration = Duration::from_millis(100);
/// A pair request is a few short strings.
const BODY_CAP: usize = 4096;

/// This machine as a phone names it: (environmentId = this machine's device id, label = its name). One function for
/// the pairing 200 and the phone router's first frame, so the two always agree (M-A).
pub fn phone_machine(host: &dyn WsHost) -> Option<(String, String)> {
    host.this_machine().map(|m| (m.node_id, m.name))
}

#[derive(Debug)]
enum ConnState {
    Idle,
    Started {
        pairing_id: String,
        decided: watch::Receiver<Option<Decision>>,
    },
    Cancelled,
}

/// One pairing stream: the identity Pen proved and the pairing its POST raised.
#[derive(Debug)]
struct PairingConn {
    pairing: ServicePairing,
    started: tokio::sync::Mutex<ConnState>,
}

#[derive(Debug, Clone)]
struct PairingAddr(Arc<PairingConn>);

struct PairingListener {
    rx: mpsc::Receiver<(PeerIo, ServicePairing)>,
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, PairingListener>>
    for PairingAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, PairingListener>) -> Self {
        stream.remote_addr().clone()
    }
}

impl axum::serve::Listener for PairingListener {
    type Io = PeerIo;
    type Addr = PairingAddr;

    async fn accept(&mut self) -> (PeerIo, PairingAddr) {
        match self.rx.recv().await {
            Some((io, pairing)) => (
                io,
                PairingAddr(Arc::new(PairingConn {
                    pairing,
                    started: tokio::sync::Mutex::new(ConnState::Idle),
                })),
            ),
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<PairingAddr> {
        Ok(PairingAddr(Arc::new(PairingConn {
            pairing: ServicePairing {
                invite: String::new(),
                noise_pub: String::new(),
                sas: String::new(),
            },
            started: tokio::sync::Mutex::new(ConnState::Idle),
        })))
    }
}

#[derive(Clone)]
struct PairingApp {
    machine: MachineFn,
    phones: Arc<Phones>,
}

/// Who this machine is for a phone, asked at answer time ([phone_machine] on the host).
pub type MachineFn = Arc<dyn Fn() -> Option<(String, String)> + Send + Sync>;

/// Strict `Origin` and `Sec-Fetch-Site` validation for phone pairing HTTP and phone WebSocket
/// endpoints.
///
/// Native mobile clients communicating over Pen do not send browser `Origin` or `Sec-Fetch-Site`
/// headers and continue to pass. Any browser request carrying a duplicate, malformed, `"null"`,
/// or untrusted `Origin` (or cross-site/same-site fetch metadata without a trusted app origin) is
/// rejected fail-closed with `403 Forbidden`.
pub(crate) fn validate_origin(headers: &HeaderMap) -> Result<(), GuardRejection> {
    let mut origins = headers.get_all(ORIGIN).iter();
    let trusted_origin = if let Some(raw_value) = origins.next() {
        if origins.next().is_some() {
            return Err(GuardRejection::DuplicateOrigin);
        }
        let raw_str = raw_value
            .to_str()
            .map_err(|_| GuardRejection::InvalidOrigin)?;
        let canonical =
            parse_canonical_origin(raw_str).map_err(|_| GuardRejection::InvalidOrigin)?;
        if !DESKTOP_RENDERER_ORIGINS.contains(&canonical.as_str()) {
            return Err(GuardRejection::OriginNotAllowed);
        }
        true
    } else {
        false
    };

    let fetch_site_header = HeaderName::from_static("sec-fetch-site");
    let mut fetch_sites = headers.get_all(&fetch_site_header).iter();
    if let Some(raw_value) = fetch_sites.next() {
        if fetch_sites.next().is_some() {
            return Err(GuardRejection::DuplicateSecFetchSite);
        }
        let raw_str = raw_value
            .to_str()
            .map_err(|_| GuardRejection::InvalidSecFetchSite)?;
        if !raw_str.is_ascii() || raw_str.bytes().any(|b| b.is_ascii_control()) {
            return Err(GuardRejection::InvalidSecFetchSite);
        }
        match raw_str.trim().to_ascii_lowercase().as_str() {
            "same-origin" => {}
            "none" if trusted_origin => {}
            "none" => return Err(GuardRejection::FetchMetadataRejected),
            "same-site" if trusted_origin => {}
            "same-site" => return Err(GuardRejection::SameSiteRejected),
            "cross-site" if trusted_origin => {}
            "cross-site" => return Err(GuardRejection::CrossSiteRejected),
            _ => return Err(GuardRejection::InvalidSecFetchSite),
        }
    }

    Ok(())
}

async fn pairing_origin_middleware(req: Request<Body>, next: Next) -> Response {
    if let Err(rejection) = validate_origin(req.headers()) {
        tracing::warn!(
            reason = rejection.reason(),
            method = %req.method(),
            "phone_pairing rejected request with untrusted origin"
        );
        return rejection.into_response();
    }
    next.run(req).await
}

/// The pairing router (only ever served by [serve_pairings]).
pub fn pairing_router(machine: MachineFn, phones: Arc<Phones>) -> Router {
    Router::new()
        .route(PAIR_PATH, axum::routing::post(pair))
        .route(PAIR_RESULT_PATH, axum::routing::get(result))
        .route(PAIR_CANCEL_PATH, axum::routing::post(cancel))
        .layer(middleware::from_fn(pairing_origin_middleware))
        .layer(DefaultBodyLimit::max(BODY_CAP))
        .with_state(PairingApp { machine, phones })
}

/// Serves pairing streams (Pen pairing deliveries) with [pairing_router] until dropped.
pub async fn serve_pairings(streams: mpsc::Receiver<(PeerIo, ServicePairing)>, router: Router) {
    let _ = axum::serve(
        PairingListener { rx: streams },
        router.into_make_service_with_connect_info::<PairingAddr>(),
    )
    .await;
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairBody {
    name: String,
    platform: String,
    #[allow(dead_code)]
    app_version: String,
    #[serde(default)]
    replaces_device_id: Option<String>,
    /// Optional Ed25519 approval signing public key (43-char base64url) bound interactively during
    /// the 6-digit SAS pairing ceremony when accompanied by a valid `PhoneBindPairV1` signature.
    #[serde(default)]
    sign_pub: Option<String>,
    /// Base64url 64-byte Ed25519 signature over `PhoneBindPairV1(noisePub, sas/handshakeHash, signPub)`.
    #[serde(default)]
    sign_pub_proof: Option<String>,
}

fn refused(reason: &'static str) -> Response {
    (
        StatusCode::CONFLICT,
        axum::Json(serde_json::json!({ "reason": reason })),
    )
        .into_response()
}

fn queue_full() -> Response {
    let mut response = (
        StatusCode::TOO_MANY_REQUESTS,
        axum::Json(serde_json::json!({
            "reason": "too_many_pending",
            "message": "too many pairing requests are already pending",
        })),
    )
        .into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn is_phone_id(s: &str) -> bool {
    s.len() == 26
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
}

async fn pair(
    State(app): State<PairingApp>,
    ConnectInfo(PairingAddr(conn)): ConnectInfo<PairingAddr>,
    body: Bytes,
) -> Response {
    let Ok(body) = serde_json::from_slice::<PairBody>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    // the rules of the phone_pairing frame that shows them (a value it refuses would never reach the desktop)
    let name = body.name.trim();
    let platform = body.platform.trim().to_ascii_lowercase();
    if !goat2_contracts::phone::valid_name(name)
        || !goat2_contracts::phone::valid_platform(&platform)
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    // a replaced phone only by a well formed id; anything else replaces nothing
    let replaces = body.replaces_device_id.filter(|id| is_phone_id(id));
    let mut started = conn.started.lock().await;
    match &*started {
        ConnState::Started { .. } => {
            // one pairing per stream; a repeat of the request answers the same
            return StatusCode::ACCEPTED.into_response();
        }
        ConnState::Cancelled => return refused("cancelled"),
        ConnState::Idle => {}
    }
    let Some(code) = goat2_mesh::pen::pair_code_from_sas(&conn.pairing.sas) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    // Verify optional Ed25519 approval signPub proof (`PhoneBindPairV1`) before interactive SAS
    // confirmation. Malformed or forged proof fails closed with 400 (never silently drops).
    let verified_sign_pub = match (body.sign_pub.as_deref(), body.sign_pub_proof.as_deref()) {
        (None, None) => None,
        (Some(sp_raw), Some(proof_raw)) => {
            let (Some(noise32), Some(sas32), Some(sign32), Some(sig64)) = (
                goat2_host_mesh::qr_crypto::decode_b64url_32(&conn.pairing.noise_pub),
                goat2_host_mesh::qr_crypto::decode_b64url_32(&conn.pairing.sas),
                goat2_host_mesh::qr_crypto::decode_b64url_32(sp_raw),
                goat2_host_mesh::qr_crypto::decode_b64url_64(proof_raw),
            ) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            let transcript =
                goat2_host_mesh::qr_crypto::phone_bind_pair_v1(&noise32, &sas32, &sign32);
            if !goat2_host_mesh::qr_crypto::verify_ed25519(&sign32, &transcript, &sig64) {
                return StatusCode::FORBIDDEN.into_response();
            }
            Some(sp_raw.to_owned())
        }
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    match app.phones.start_pairing_with_sign_pub(
        &conn.pairing.invite,
        &conn.pairing.noise_pub,
        verified_sign_pub,
        code,
        name.to_owned(),
        platform,
        replaces,
    ) {
        Ok((pairing_id, decided)) => {
            tracing::info!("phone pairing waits for the person");
            *started = ConnState::Started {
                pairing_id,
                decided,
            };
            StatusCode::ACCEPTED.into_response()
        }
        Err(StartPairingError::Expired) => refused("expired"),
        Err(StartPairingError::QueueFull) => queue_full(),
    }
}

fn requested_hold_duration(headers: &HeaderMap) -> Duration {
    headers
        .get(PAIR_HOLD_MS_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|ms| Duration::from_millis(ms).clamp(MIN_RESULT_HOLD, RESULT_HOLD))
        .unwrap_or(RESULT_HOLD)
}

async fn result(
    State(app): State<PairingApp>,
    ConnectInfo(PairingAddr(conn)): ConnectInfo<PairingAddr>,
    headers: HeaderMap,
) -> Response {
    let mut decided = match &*conn.started.lock().await {
        ConnState::Started { decided, .. } => decided.clone(),
        ConnState::Cancelled => return refused("cancelled"),
        ConnState::Idle => return refused("expired"),
    };
    let hold = requested_hold_duration(&headers);
    let decision = match tokio::time::timeout(hold, decided.wait_for(Option::is_some)).await {
        Err(_) => return StatusCode::NO_CONTENT.into_response(),
        // the pairing went without an answer (cannot happen: every end sends one)
        Ok(Err(_)) => return refused("expired"),
        Ok(Ok(d)) => match d.clone() {
            Some(decision) => decision,
            // `wait_for` returned it as Some; a cleared decision reads like a pairing without an answer.
            None => return refused("expired"),
        },
    };
    match decision {
        Decision::Refused(reason) => refused(reason),
        Decision::Accepted { device_id } => match (app.machine)() {
            Some((environment_id, label)) => axum::Json(serde_json::json!({
                "deviceId": device_id,
                "environmentId": environment_id,
                "label": label,
            }))
            .into_response(),
            // answer_phone_pairing refuses an accept while this machine's identity is unknown
            None => refused("expired"),
        },
    }
}

/// Phone-side cancel for the pairing opened on this exact Noise session (#6752).
/// Idempotent (`204 No Content`, `Cache-Control: no-store`).
async fn cancel(
    State(app): State<PairingApp>,
    ConnectInfo(PairingAddr(conn)): ConnectInfo<PairingAddr>,
) -> Response {
    let pairing_id = {
        let mut started = conn.started.lock().await;
        match std::mem::replace(&mut *started, ConnState::Cancelled) {
            ConnState::Started { pairing_id, .. } => Some(pairing_id),
            ConnState::Idle | ConnState::Cancelled => None,
        }
    };
    if let Some(pairing_id) = pairing_id {
        let cancelled = app
            .phones
            .cancel_pairing(&pairing_id, &conn.pairing.noise_pub)
            .await;
        if cancelled {
            tracing::info!("phone cancelled its pending pairing request");
        }
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
#[path = "phone_pairing_tests.rs"]
mod tests;
