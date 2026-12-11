//! HTTP routes for C4 Mobile QR Permanent Mesh Join, Ephemeral Temporary Web Sessions,
//! 1-tap device revocation, and LocalUiOnly approval signing-key confirmation.
//!
//! Security invariants:
//! - Local-UI routes require Bearer `ui_token` + `http_guard` CORS enforcement.
//! - Owner-phone routes mount ONLY on `phone_account_router` behind `require_paired_phone` AND
//!   `require_owner_phone_account_access` (`PhoneTrustLevel::Owner` + `settings:write` +
//!   `orchestration:operate`; unlisted `account_verified` browsers and `TemporaryWeb` sessions are
//!   rejected with 403).
//! - Approval sign-key first-bind confirmation (`/api/account/phone/bind-sign-key/{pending,approve,deny}`)
//!   is strictly LocalUiOnly and NEVER mounted on `phone_account_router`.
//! - `inspect` NEVER returns `verifyCode` and NEVER returns raw assertions, JWTs, or private keys.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use goat2_contracts::{TemporaryWebSessionRow, valid_web_session_id};
use goat2_host_mesh::phones::{Phones, SignKeyBindError};
use goat2_host_mesh::qr_crypto::{
    decode_b64url_32, decode_b64url_64, phone_bind_session_v1, verify_ed25519,
};
use goat2_host_mesh::temp_web_sessions::{TemporaryWebSessions, format_rfc3339_ms};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    AccountHttpState, MAX_BODY_BYTES, PEN_MUTATION_TIMEOUT, PEN_STATUS_TIMEOUT, PenAccountClient,
    PenAccountError, attach_origin_cors, auth_ok, clean_str, json_response, pen_error_response,
    read_bounded_body, shared_temp_web_sessions_for_data_dir,
};
use crate::ws::phone::VerifiedOwnerPhone;

fn resolve_phones(state: &AccountHttpState) -> Option<Arc<Phones>> {
    state.host.as_ref().and_then(|h| h.phones()).or_else(|| {
        state
            .data_dir
            .as_deref()
            .map(|dir| Arc::new(Phones::load(dir)))
    })
}

fn resolve_temp_web(state: &AccountHttpState) -> Arc<TemporaryWebSessions> {
    state
        .data_dir
        .as_deref()
        .map(shared_temp_web_sessions_for_data_dir)
        .unwrap_or_else(TemporaryWebSessions::in_memory)
}

fn valid_b64url_token(s: &str, min_len: usize, max_len: usize) -> bool {
    (min_len..=max_len).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn valid_six_digit_code(s: &str) -> bool {
    let trimmed = s.trim();
    let digits: String = trimmed
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit())
}

fn valid_device_id(s: &str) -> bool {
    let trimmed = s.trim();
    (4..=128).contains(&trimmed.len())
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeWebSessionBody {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PhoneBindDecisionBody {
    bind_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PhoneBindRequestBody {
    mesh_id: String,
    pairing_gen: u64,
    sign_pub: String,
    proof: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QrMeshJoinInspectBody {
    request_id: String,
    challenge: String,
    device_pub_key_hash: String,
    target_mesh_id: String,
    account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QrMeshJoinApproveBody {
    request_id: String,
    challenge: String,
    verify_code: String,
    device_pub_key_hash: String,
    signature: String,
    approved_at_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeDeviceBody {
    #[serde(default)]
    node_id: Option<String>,
    #[serde(default)]
    phone_id: Option<String>,
    #[serde(default)]
    compromised: bool,
}

fn parse_pen_timestamp_rfc3339(entry: &Value, ms_key: &str, str_key: &str) -> Option<String> {
    if let Some(ms) = entry.get(ms_key).and_then(Value::as_i64)
        && ms > 0
    {
        return Some(format_rfc3339_ms(ms));
    }
    if let Some(ms_u64) = entry.get(ms_key).and_then(Value::as_u64)
        && let Ok(ms) = i64::try_from(ms_u64)
        && ms > 0
    {
        return Some(format_rfc3339_ms(ms));
    }
    clean_str(entry.get(str_key), 64)
}

const MAX_REPLAY_BACKOFF: Duration = Duration::from_secs(30);

/// Replays any durable pending temporary-web-session revocations to Pen until acknowledged.
/// Returns `true` when no pending Pen revocations remain.
pub async fn replay_pending_pen_revocations_with_client(
    client: &dyn PenAccountClient,
    temp_web: &TemporaryWebSessions,
) -> bool {
    let pending = temp_web.pending_pen_revocations();
    if pending.revoke_all {
        if client
            .call(
                json!({ "op": "temp_web.revoke", "all": true }),
                PEN_MUTATION_TIMEOUT,
            )
            .await
            .is_ok()
        {
            let _ = temp_web.mark_pen_revoked_all(pending.rev_counter, &pending.session_ids);
        }
    } else {
        for session_id in &pending.session_ids {
            if client
                .call(
                    json!({ "op": "temp_web.revoke", "sessionId": session_id }),
                    PEN_MUTATION_TIMEOUT,
                )
                .await
                .is_ok()
            {
                let _ = temp_web.mark_pen_revoked(session_id);
            } else {
                // Stop retrying the rest of the queue on the first Pen outage so we do not stall
                // callers with repeated timeouts.
                break;
            }
        }
    }
    let after = temp_web.pending_pen_revocations();
    !after.revoke_all && after.session_ids.is_empty()
}

async fn replay_pending_pen_revocations(state: &AccountHttpState, temp_web: &TemporaryWebSessions) {
    let _ = replay_pending_pen_revocations_with_client(state.client.as_ref(), temp_web).await;
}

/// Autonomous bounded retry loop that replays durable pending temporary-web revocations on host/Pen
/// startup and recovery, and immediately whenever `temp_web.watch_revocations()` advances, without
/// requiring any subsequent HTTP request.
pub fn spawn_temp_web_revocation_replay_loop(
    client: Arc<dyn PenAccountClient>,
    temp_web: Arc<TemporaryWebSessions>,
    base_retry_delay: Duration,
) -> tokio::task::JoinHandle<()> {
    let base_delay = base_retry_delay.max(Duration::from_millis(10));
    tokio::spawn(async move {
        let mut rev_rx = temp_web.watch_revocations();
        let mut delay = base_delay;
        loop {
            let drained =
                replay_pending_pen_revocations_with_client(client.as_ref(), &temp_web).await;
            if drained {
                delay = base_delay;
                if rev_rx.changed().await.is_err() {
                    break;
                }
            } else {
                let wait = delay;
                delay = delay.saturating_mul(2).min(MAX_REPLAY_BACKOFF);
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    changed = rev_rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        delay = base_delay;
                    }
                }
            }
        }
    })
}

async fn handle_list_web_sessions(state: &AccountHttpState) -> Response {
    let temp_web = resolve_temp_web(state);
    // Replay any durable revocations that previously missed Pen during a partition/outage.
    replay_pending_pen_revocations(state, &temp_web).await;

    let mut rows: Vec<TemporaryWebSessionRow> = temp_web.list();
    let mut pending = temp_web.pending_pen_revocations();
    // Surface locally-revoked sessions whose Pen acknowledgement is still pending so owners can
    // see pending_revoke rows across refreshes and restarts until Pen acknowledges.
    for row in &pending.rows {
        if !rows.iter().any(|r| r.session_id == row.session_id) {
            rows.push(row.clone());
        }
    }

    // Merge Pen-tracked active temporary web sessions (e.g. granted before WS upgrade or after
    // host restart) while keeping the host's live connected state authoritative.
    if let Ok(raw) = state
        .client
        .call(json!({ "op": "temp_web.list" }), PEN_STATUS_TIMEOUT)
        .await
        && let Some(list) = raw.get("sessions").and_then(Value::as_array)
    {
        for entry in list.iter().take(64) {
            let Some(session_id) = clean_str(entry.get("sessionId"), 64) else {
                continue;
            };
            if rows.iter().any(|r| r.session_id == session_id) {
                continue;
            }
            let Some(origin) = clean_str(entry.get("origin"), 128) else {
                continue;
            };
            let Some(approver_phone_id) = clean_str(entry.get("approverPhoneId"), 32) else {
                continue;
            };
            let Some(created_at) = parse_pen_timestamp_rfc3339(entry, "issuedAtMs", "createdAt")
            else {
                continue;
            };
            let Some(expires_at) = parse_pen_timestamp_rfc3339(entry, "expiresAtMs", "expiresAt")
            else {
                continue;
            };
            let last_active_at =
                parse_pen_timestamp_rfc3339(entry, "lastActiveAtMs", "lastActiveAt")
                    .unwrap_or_else(|| created_at.clone());

            // If Pen still lists a session that this host already revoked locally, replay the
            // revoke immediately; if Pen still fails to acknowledge, keep the row visible as
            // pending instead of hiding a still-live Pen session from the owner.
            if temp_web.is_revoked(&session_id) {
                if state
                    .client
                    .call(
                        json!({ "op": "temp_web.revoke", "sessionId": &session_id }),
                        PEN_MUTATION_TIMEOUT,
                    )
                    .await
                    .is_ok()
                {
                    let _ = temp_web.mark_pen_revoked(&session_id);
                    continue;
                }
                if !pending.session_ids.contains(&session_id) {
                    pending.session_ids.push(session_id.clone());
                }
            }

            rows.push(TemporaryWebSessionRow {
                session_id,
                origin,
                browser_label: clean_str(entry.get("browserLabel"), 128),
                ip_region: clean_str(entry.get("ipRegion"), 128),
                approver_phone_id,
                created_at,
                expires_at,
                last_active_at,
                connected: false,
            });
        }
    }
    json_response(
        StatusCode::OK,
        json!({
            "sessions": rows,
            "pendingRevocations": pending.session_ids,
            "pendingRevokeAll": pending.revoke_all,
            "storageBroken": temp_web.is_storage_broken(),
        }),
    )
}

async fn handle_revoke_web_sessions(
    state: &AccountHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Response {
    let bytes = match read_bounded_body(headers, body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(resp) => return *resp,
    };
    let parsed: RevokeWebSessionBody = match serde_json::from_slice(&bytes) {
        Ok(req) => req,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
            );
        }
    };
    let temp_web = resolve_temp_web(state);
    if parsed.all {
        let (revoked_count, saved) = temp_web.revoke_all();
        let pending_before = temp_web.pending_pen_revocations();
        let pen_ok = state
            .client
            .call(
                json!({ "op": "temp_web.revoke", "all": true }),
                PEN_MUTATION_TIMEOUT,
            )
            .await
            .is_ok();
        if pen_ok {
            let _ = temp_web
                .mark_pen_revoked_all(pending_before.rev_counter, &pending_before.session_ids);
        }
        let status = if saved && pen_ok && !temp_web.is_storage_broken() {
            "revoked"
        } else {
            "pending_revoke"
        };
        return json_response(
            StatusCode::OK,
            json!({
                "revoked": true,
                "all": true,
                "revokedCount": revoked_count,
                "status": status,
                "durableLocalFence": saved,
                "penAcknowledged": pen_ok,
            }),
        );
    }
    let Some(session_id) = parsed.session_id.as_deref().map(str::trim) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "session_id_required", "message": "sessionId or all: true is required" }),
        );
    };
    if !valid_web_session_id(session_id) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_session_id", "message": "invalid temporary web session id" }),
        );
    }
    let outcome = temp_web.revoke(session_id);
    let pen_ok = state
        .client
        .call(
            json!({ "op": "temp_web.revoke", "sessionId": session_id }),
            PEN_MUTATION_TIMEOUT,
        )
        .await
        .is_ok();
    if pen_ok {
        let _ = temp_web.mark_pen_revoked(session_id);
        // Drain any other previously queued revocations while Pen is confirmed reachable.
        replay_pending_pen_revocations(state, &temp_web).await;
    }
    let status = if outcome.saved && pen_ok && !temp_web.is_storage_broken() {
        "revoked"
    } else {
        "pending_revoke"
    };
    json_response(
        StatusCode::OK,
        json!({
            "revoked": true,
            "sessionId": outcome.session_id,
            "wasActive": outcome.was_active,
            "status": status,
            "durableLocalFence": outcome.saved,
            "penAcknowledged": pen_ok,
        }),
    )
}

pub(super) async fn get_web_sessions_local(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        let mut r = json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "unauthorized", "message": "missing or invalid bearer token" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    }
    let mut r = handle_list_web_sessions(&state).await;
    attach_origin_cors(&state.http_guard, &headers, &mut r);
    r
}

pub(super) async fn post_web_sessions_revoke_local(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        let mut r = json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "unauthorized", "message": "missing or invalid bearer token" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    }
    let mut r = handle_revoke_web_sessions(&state, &headers, body).await;
    attach_origin_cors(&state.http_guard, &headers, &mut r);
    r
}

pub(super) async fn get_phone_bind_pending_local(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        let mut r = json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "unauthorized", "message": "missing or invalid bearer token" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    }
    let binds = resolve_phones(&state)
        .map(|p| p.pending_sign_key_binds())
        .unwrap_or_default();
    let mut r = json_response(StatusCode::OK, json!({ "requests": binds }));
    attach_origin_cors(&state.http_guard, &headers, &mut r);
    r
}

pub(super) async fn post_phone_bind_approve_local(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    handle_phone_bind_decision_local(state, headers, body, true).await
}

pub(super) async fn post_phone_bind_deny_local(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    handle_phone_bind_decision_local(state, headers, body, false).await
}

async fn handle_phone_bind_decision_local(
    state: AccountHttpState,
    headers: HeaderMap,
    body: Body,
    accept: bool,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        let mut r = json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "unauthorized", "message": "missing or invalid bearer token" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    }
    let bytes = match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(mut resp) => {
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            return *resp;
        }
    };
    let parsed: PhoneBindDecisionBody = match serde_json::from_slice(&bytes) {
        Ok(req) => req,
        Err(_) => {
            let mut r = json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
            );
            attach_origin_cors(&state.http_guard, &headers, &mut r);
            return r;
        }
    };
    let bind_id = parsed.bind_id.trim();
    if bind_id.is_empty() || bind_id.len() > 64 {
        let mut r = json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_bind_id", "message": "valid bindId is required" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    }
    let Some(phones) = resolve_phones(&state) else {
        let mut r = json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "phones_unavailable", "message": "phone store is unavailable" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    };
    let mut r = match phones.answer_sign_key_bind(bind_id, accept).await {
        Ok(entry) => json_response(
            StatusCode::OK,
            json!({
                "bindId": entry.bind_id,
                "phoneId": entry.phone_id,
                "signPub": entry.sign_pub,
                "state": if accept { "bound" } else { "denied" },
            }),
        ),
        Err(SignKeyBindError::NotFound) => json_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "bind_not_found", "message": "pending sign-key bind request was not found or expired" }),
        ),
        Err(SignKeyBindError::AlreadyBound) => json_response(
            StatusCode::CONFLICT,
            json!({ "error": "already_bound", "message": "this phone already has an immutable approval signing key; re-pair to rotate" }),
        ),
        Err(SignKeyBindError::ExpiredOrChanged) => json_response(
            StatusCode::CONFLICT,
            json!({ "error": "pairing_changed", "message": "phone pairing generation changed before confirmation" }),
        ),
        Err(SignKeyBindError::InvalidKey | SignKeyBindError::NotListed) => json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_phone", "message": "phone is not eligible for approval sign-key binding" }),
        ),
        Err(SignKeyBindError::NotSaved) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "save_failed", "message": "could not save pinned approval signing key" }),
        ),
    };
    attach_origin_cors(&state.http_guard, &headers, &mut r);
    r
}

pub(super) async fn phone_get_web_sessions(State(state): State<AccountHttpState>) -> Response {
    handle_list_web_sessions(&state).await
}

pub(super) async fn phone_post_web_sessions_revoke(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    handle_revoke_web_sessions(&state, &headers, body).await
}

/// Owner phone requests one-time binding of its dedicated biometric-protected Ed25519 approval
/// signing key. Verifies `PhoneBindSessionV1` proof and queues a LocalUiOnly Desktop confirmation
/// (never auto-binds silently).
pub(super) async fn phone_post_bind_sign_key(
    State(state): State<AccountHttpState>,
    verified: Option<axum::Extension<VerifiedOwnerPhone>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(axum::Extension(phone)) = verified else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({ "error": "owner_phone_pairing_required", "message": "Requires a listed owner phone pairing." }),
        );
    };
    let bytes = match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(resp) => return *resp,
    };
    let req: PhoneBindRequestBody = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
            );
        }
    };
    let Some(phones) = resolve_phones(&state) else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "phones_unavailable", "message": "phone store is unavailable" }),
        );
    };
    let (Some(noise_pub_bytes), Some(sign_pub_bytes), Some(proof_bytes)) = (
        decode_b64url_32(&phone.noise_pub),
        decode_b64url_32(&req.sign_pub),
        decode_b64url_64(&req.proof),
    ) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_key_or_proof", "message": "invalid Ed25519 public key or proof encoding" }),
        );
    };
    if req.pairing_gen != phones.current_pairing_gen() {
        return json_response(
            StatusCode::CONFLICT,
            json!({
                "error": "pairing_gen_mismatch",
                "pairingGen": phones.current_pairing_gen(),
                "message": "phone pairing generation mismatch; refresh and retry"
            }),
        );
    }
    let transcript = phone_bind_session_v1(
        req.mesh_id.trim(),
        &phone.phone_id,
        req.pairing_gen,
        &noise_pub_bytes,
        &sign_pub_bytes,
    );
    if !verify_ed25519(&sign_pub_bytes, &transcript, &proof_bytes) {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({ "error": "invalid_proof", "message": "Ed25519 proof of possession failed verification" }),
        );
    }
    match phones.request_sign_key_bind(&phone.phone_id, &phone.noise_pub, req.sign_pub) {
        Ok(entry) if entry.bind_id.is_empty() => json_response(
            StatusCode::OK,
            json!({
                "state": "already_bound_same_key",
                "phoneId": entry.phone_id,
                "signPub": entry.sign_pub,
            }),
        ),
        Ok(entry) => json_response(
            StatusCode::ACCEPTED,
            json!({
                "state": "pending_owner_confirmation",
                "bindId": entry.bind_id,
                "phoneId": entry.phone_id,
                "signPub": entry.sign_pub,
                "pairingGen": entry.pairing_gen,
                "expiresAtMs": entry.expires_at_ms,
            }),
        ),
        Err(SignKeyBindError::AlreadyBound) => json_response(
            StatusCode::CONFLICT,
            json!({ "error": "already_bound", "message": "this phone already has a pinned approval signing key; re-pair to rotate" }),
        ),
        Err(SignKeyBindError::NotListed) => json_response(
            StatusCode::FORBIDDEN,
            json!({ "error": "owner_phone_pairing_required", "message": "phone is not listed as an owner phone" }),
        ),
        Err(_) => json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "bind_request_failed", "message": "could not queue sign-key bind confirmation" }),
        ),
    }
}

/// Owner phone inspects a scanned `goat2-approve:mesh/v1` QR payload against Pen's authoritative
/// pending join state. NEVER returns `verifyCode` or raw assertions/keys.
pub(super) async fn phone_post_qr_mesh_join_inspect(
    State(state): State<AccountHttpState>,
    verified: Option<axum::Extension<VerifiedOwnerPhone>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(axum::Extension(_phone)) = verified else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({ "error": "owner_phone_pairing_required", "message": "Requires a listed owner phone pairing." }),
        );
    };
    let bytes = match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(resp) => return *resp,
    };
    let req: QrMeshJoinInspectBody = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
            );
        }
    };
    if !valid_b64url_token(&req.request_id, 12, 64)
        || !valid_b64url_token(&req.challenge, 22, 64)
        || decode_b64url_32(&req.device_pub_key_hash).is_none()
        || !valid_b64url_token(&req.target_mesh_id, 1, 128)
        || !valid_b64url_token(&req.account_id, 1, 128)
    {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_qr_payload", "message": "malformed mesh join QR parameters" }),
        );
    }
    match state
        .client
        .call(
            json!({
                "op": "account.qr.inspect",
                "requestId": req.request_id,
                "joinChallenge": req.challenge,
                "newDevicePubKeyHash": req.device_pub_key_hash,
            }),
            PEN_STATUS_TIMEOUT,
        )
        .await
    {
        Ok(raw) => {
            // Explicitly project ONLY safe display & transcript-binding fields (never verifyCode).
            let out = json!({
                "requestId": clean_str(raw.get("requestId"), 64).unwrap_or(req.request_id),
                "meshId": clean_str(raw.get("meshId"), 128).unwrap_or(req.target_mesh_id),
                "accountId": clean_str(raw.get("accountId"), 128).unwrap_or(req.account_id),
                "approverNodeId": clean_str(raw.get("approverNodeId"), 128),
                "deviceName": clean_str(raw.get("deviceName").or_else(|| raw.get("name")), 128),
                "os": clean_str(raw.get("deviceOs").or_else(|| raw.get("os")), 64),
                "observedIp": clean_str(raw.get("observedIp"), 64),
                "region": clean_str(raw.get("ipRegion").or_else(|| raw.get("region")), 64),
                "email": clean_str(raw.get("email"), 254),
                "hostFingerprint": clean_str(raw.get("hostFingerprint").or_else(|| raw.get("fingerprint")), 128),
                "devicePubKeyHash": clean_str(raw.get("newDevicePubKeyHash").or_else(|| raw.get("devicePubKeyHash")), 64).unwrap_or(req.device_pub_key_hash),
                "newDeviceSignPub": clean_str(raw.get("newDeviceSignPub"), 64),
                "newDeviceNoisePub": clean_str(raw.get("newDeviceNoisePub"), 64),
                "qrExpiresAtMs": raw.get("qrExpiresAt").or_else(|| raw.get("qrExpiresAtMs")).and_then(Value::as_u64),
                "expiresAtMs": raw.get("expiresAtMs").and_then(Value::as_u64),
            });
            json_response(StatusCode::OK, out)
        }
        Err(PenAccountError::Refused(msg)) => map_qr_pen_error(&msg),
        Err(err) => pen_error_response(err),
    }
}

/// Owner phone submits its biometric-gated Ed25519 signature over `MeshJoinApproveV1` plus the
/// owner-typed 6-digit `verifyCode`. Requires an immutable pinned `sign_pub` in `Phones`.
pub(super) async fn phone_post_qr_mesh_join_approve(
    State(state): State<AccountHttpState>,
    verified: Option<axum::Extension<VerifiedOwnerPhone>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(axum::Extension(phone)) = verified else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({ "error": "owner_phone_pairing_required", "message": "Requires a listed owner phone pairing." }),
        );
    };
    let Some(phones) = resolve_phones(&state) else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "phones_unavailable", "message": "phone store is unavailable" }),
        );
    };
    let Some(_pinned_sign_pub) = phones.sign_pub_for(&phone.phone_id, &phone.noise_pub) else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": "approval_sign_key_required",
                "message": "This phone does not have a pinned biometric approval signing key yet. Confirm key binding on this computer or re-pair."
            }),
        );
    };
    let bytes = match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(resp) => return *resp,
    };
    let req: QrMeshJoinApproveBody = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
            );
        }
    };
    if !valid_b64url_token(&req.request_id, 12, 64)
        || !valid_b64url_token(&req.challenge, 22, 64)
        || !valid_six_digit_code(&req.verify_code)
        || decode_b64url_32(&req.device_pub_key_hash).is_none()
        || decode_b64url_64(&req.signature).is_none()
    {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_approval_payload", "message": "malformed QR mesh join approval payload" }),
        );
    }
    let _mutation_guard = state.mutation_lock.lock().await;
    match state
        .client
        .call(
            json!({
                "op": "account.qr.approve",
                "requestId": req.request_id,
                "joinChallenge": req.challenge,
                "newDevicePubKeyHash": req.device_pub_key_hash,
                "verifyCode": req.verify_code,
                "approverPhoneId": phone.phone_id,
                "approvedAtMs": req.approved_at_ms,
                "signature": req.signature,
            }),
            PEN_MUTATION_TIMEOUT,
        )
        .await
    {
        Ok(raw) => json_response(
            StatusCode::OK,
            json!({
                "state": clean_str(raw.get("state"), 32).unwrap_or_else(|| "approved".to_owned()),
                "requestId": req.request_id,
            }),
        ),
        Err(PenAccountError::Refused(msg)) => map_qr_pen_error(&msg),
        Err(err) => pen_error_response(err),
    }
}

/// Owner phone 1-tap revocation of either a Pen mesh member (`nodeId`) or a paired phone
/// (`phoneId`).
pub(super) async fn phone_post_devices_revoke(
    State(state): State<AccountHttpState>,
    verified: Option<axum::Extension<VerifiedOwnerPhone>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(axum::Extension(_phone)) = verified else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({ "error": "owner_phone_pairing_required", "message": "Requires a listed owner phone pairing." }),
        );
    };
    let bytes = match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(resp) => return *resp,
    };
    let req: RevokeDeviceBody = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
            );
        }
    };
    let _mutation_guard = state.mutation_lock.lock().await;
    if let Some(node_id) = req.node_id.as_deref().map(str::trim) {
        if !valid_device_id(node_id) {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_node_id", "message": "invalid mesh node id" }),
            );
        }
        return match state
            .client
            .call(
                json!({
                    "op": "revoke",
                    "subject": node_id,
                    "compromised": req.compromised,
                }),
                PEN_MUTATION_TIMEOUT,
            )
            .await
        {
            Ok(raw) => json_response(
                StatusCode::OK,
                json!({
                    "revoked": true,
                    "kind": "mesh_member",
                    "nodeId": node_id,
                    "results": raw.get("results").cloned().unwrap_or(Value::Null),
                }),
            ),
            Err(err) => pen_error_response(err),
        };
    }
    if let Some(phone_id) = req.phone_id.as_deref().map(str::trim) {
        if !valid_device_id(phone_id) {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_phone_id", "message": "invalid paired phone id" }),
            );
        }
        let Some(phones) = resolve_phones(&state) else {
            return json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "error": "phones_unavailable", "message": "phone store is unavailable" }),
            );
        };
        return match phones.remove(&[phone_id.to_owned()]).await {
            Ok(()) => json_response(
                StatusCode::OK,
                json!({
                    "revoked": true,
                    "kind": "phone",
                    "phoneId": phone_id,
                }),
            ),
            Err(_) => json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "error": "phone_revoke_failed", "message": "could not remove paired phone" }),
            ),
        };
    }
    json_response(
        StatusCode::BAD_REQUEST,
        json!({ "error": "target_required", "message": "either nodeId or phoneId is required" }),
    )
}

fn map_qr_pen_error(msg: &str) -> Response {
    let lower = msg.to_ascii_lowercase();
    let (status, code) = if lower.contains("expired") {
        (StatusCode::GONE, "qr_challenge_expired")
    } else if lower.contains("burned") || lower.contains("consumed") || lower.contains("replay") {
        (StatusCode::CONFLICT, "qr_challenge_burned")
    } else if lower.contains("rate_limit") || lower.contains("too many") {
        (StatusCode::TOO_MANY_REQUESTS, "rate_limited")
    } else if lower.contains("verify_code") || lower.contains("code_mismatch") {
        (StatusCode::BAD_REQUEST, "invalid_verify_code")
    } else if lower.contains("conflict_non_solo") {
        (StatusCode::CONFLICT, "conflict_non_solo")
    } else if lower.contains("signature")
        || lower.contains("sign_key")
        || lower.contains("account_mismatch")
    {
        (StatusCode::FORBIDDEN, "qr_approval_forbidden")
    } else if lower.contains("not found") || lower.contains("unknown") {
        (StatusCode::NOT_FOUND, "request_not_found")
    } else {
        (StatusCode::BAD_REQUEST, "qr_approval_refused")
    };
    json_response(status, json!({ "error": code, "message": msg }))
}
