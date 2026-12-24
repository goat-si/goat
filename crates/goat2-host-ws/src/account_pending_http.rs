//! Local-UI HTTP routes for pending account-join approvals and mesh-join status/cancellation.
//!
//! Mounted behind `http_guard::middleware` + Bearer `ui_token` auth. Never returns raw assertions,
//! JWTs, signing keys, or card bytes.

use std::path::Path;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use goat2_contracts::AccountJoinRefusalCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    AccountHttpState, MAX_BODY_BYTES, PEN_MUTATION_TIMEOUT, PEN_STATUS_TIMEOUT, attach_origin_cors,
    auth_ok, clean_str, json_response, pen_error_response, read_bounded_body, sanitize_pen_error,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountMeshJoinPayload {
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_mesh_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
    #[serde(default)]
    pub can_retry: bool,
    #[serde(default)]
    pub requires_sign_in: bool,
    #[serde(default)]
    pub registration_pending: bool,
    /// Other machines (no phones) the login service lists for the account.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listed_host_count: Option<u32>,
    /// Why `state` is `refused`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal_code: Option<AccountJoinRefusalCode>,
    /// When a denial ends (Unix ms).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub denied_until_ms: Option<i64>,
    /// The login service lets this person make another fleet the account's.
    #[serde(default)]
    pub fleet_reset_supported: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qr_request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qr_challenge: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qr_expires_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qr_approver_node_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qr_verify_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_pub_key_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingActionBody {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PhoneAdmitActionBody {
    id: String,
    #[serde(default)]
    code: Option<String>,
}

fn normalize_six_digit_code(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| *c != ' ').collect();
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

pub(super) fn host_has_paired_phones_flag(data_dir: Option<&Path>) -> bool {
    data_dir.is_some_and(goat2_host_mesh::account_join::host_has_paired_phones)
}

pub(super) fn extract_mesh_join(raw: &Value) -> Option<AccountMeshJoinPayload> {
    let mj = raw
        .get("meshJoin")
        .or_else(|| raw.get("account").and_then(|a| a.get("meshJoin")))
        .filter(|v| v.is_object())?;
    let state = clean_str(mj.get("state"), 48)?;
    let valid_state = matches!(
        state.as_str(),
        "joining"
            | "joined"
            | "pending_approval"
            | "waiting_for_online_member"
            | "conflict_non_solo"
            | "refused"
            | "expired"
    );
    if !valid_state {
        return None;
    }
    let reason = mj
        .get("reason")
        .and_then(Value::as_str)
        .map(sanitize_pen_error)
        .filter(|s| !s.is_empty());
    Some(AccountMeshJoinPayload {
        state,
        mesh_id: clean_str(mj.get("meshId"), 64),
        target_mesh_id: clean_str(mj.get("targetMeshId"), 64),
        request_id: clean_str(mj.get("requestId"), 64),
        queued_by: clean_str(mj.get("queuedBy"), 128),
        fingerprint: clean_str(mj.get("fingerprint"), 128),
        expires_at: mj.get("expiresAt").and_then(Value::as_i64),
        member_count: mj
            .get("memberCount")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        reason,
        blocker: clean_str(mj.get("blocker"), 64),
        can_retry: mj.get("canRetry").and_then(Value::as_bool).unwrap_or(false),
        requires_sign_in: mj
            .get("requiresSignIn")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        registration_pending: mj
            .get("registrationPending")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        listed_host_count: mj
            .get("listedHostCount")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        refusal_code: mj
            .get("refusalCode")
            .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        denied_until_ms: mj
            .get("deniedUntilMs")
            .and_then(Value::as_i64)
            .filter(|ms| *ms > 0),
        fleet_reset_supported: mj
            .get("fleetResetSupported")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        qr_request_id: clean_str(mj.get("qrRequestId"), 64),
        qr_challenge: clean_str(mj.get("qrChallenge"), 128),
        qr_expires_at: mj
            .get("qrExpiresAt")
            .or_else(|| mj.get("qrExpiresAtMs"))
            .and_then(Value::as_i64),
        qr_approver_node_id: clean_str(mj.get("qrApproverNodeId"), 128),
        qr_verify_code: clean_str(mj.get("qrVerifyCode"), 16),
        device_pub_key_hash: clean_str(
            mj.get("qrPubKeyHash")
                .or_else(|| mj.get("devicePubKeyHash")),
            64,
        ),
        account_id: clean_str(mj.get("accountId"), 128),
    })
}

fn validate_pending_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    Some(trimmed.to_owned())
}

pub(super) async fn get_pending(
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
    let mut response = match state
        .client
        .call(json!({ "op": "account.pending" }), PEN_STATUS_TIMEOUT)
        .await
    {
        Ok(val) => {
            let requests = goat2_host_mesh::account_join::requests_of(&val);
            json_response(StatusCode::OK, json!({ "requests": requests }))
        }
        Err(err) => pen_error_response(err),
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(super) async fn post_pending_approve(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    post_pending_action(state, headers, body, true).await
}

pub(super) async fn post_pending_deny(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    post_pending_action(state, headers, body, false).await
}

async fn post_pending_action(
    state: AccountHttpState,
    headers: HeaderMap,
    body: Body,
    approve: bool,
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
    let parsed: PendingActionBody = match serde_json::from_slice(&bytes) {
        Ok(req) => req,
        Err(_) => {
            let mut resp = json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
            );
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            return resp;
        }
    };
    let Some(id) = validate_pending_id(&parsed.id) else {
        let mut r = json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_request_id", "message": "valid pending request id is required" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    };
    let op = if approve {
        "account.approve"
    } else {
        "account.deny"
    };
    let mut response = match state
        .client
        .call(json!({ "op": op, "subject": id }), PEN_MUTATION_TIMEOUT)
        .await
    {
        Ok(_) => json_response(
            StatusCode::OK,
            json!({
                "id": id,
                "state": if approve { "approved" } else { "denied" }
            }),
        ),
        Err(err) => pen_error_response(err),
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(super) async fn post_join_cancel(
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
    let mut response = match state
        .client
        .call(json!({ "op": "account.join.cancel" }), PEN_MUTATION_TIMEOUT)
        .await
    {
        Ok(_) => json_response(StatusCode::OK, json!({ "cancelled": true })),
        Err(err) => pen_error_response(err),
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(super) async fn post_join_qr_refresh(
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
    let mut response = match state
        .client
        .call(
            json!({ "op": "account.join.qr.refresh" }),
            PEN_MUTATION_TIMEOUT,
        )
        .await
    {
        Ok(raw) => json_response(
            StatusCode::OK,
            json!({
                "requestId": clean_str(raw.get("requestId"), 64),
                "qrRequestId": clean_str(raw.get("qrRequestId").or_else(|| raw.get("requestId")), 64),
                "targetMeshId": clean_str(raw.get("targetMeshId").or_else(|| raw.get("meshId")), 64),
                "approverNodeId": clean_str(raw.get("qrApproverNodeId").or_else(|| raw.get("approverNodeId")), 128),
                "accountId": clean_str(raw.get("accountId"), 128),
                "devicePubKeyHash": clean_str(raw.get("qrPubKeyHash").or_else(|| raw.get("devicePubKeyHash")), 64),
                "qrChallenge": clean_str(raw.get("qrChallenge").or_else(|| raw.get("challenge")), 128),
                "qrExpiresAt": raw.get("qrExpiresAt").or_else(|| raw.get("qrExpiresAtMs")).and_then(Value::as_i64),
                "qrVerifyCode": clean_str(raw.get("qrVerifyCode").or_else(|| raw.get("verifyCode")), 16),
            }),
        ),
        Err(err) => pen_error_response(err),
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

fn validate_phone_admit_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !(8..=64).contains(&trimmed.len()) {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(trimmed.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneAccountAdmitItem {
    pub id: String,
    pub device_name: String,
    pub platform: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub code: String,
    pub fingerprint: String,
    pub at: u64,
    pub expires_at: u64,
}

fn parse_phone_admits(raw: &Value) -> Vec<PhoneAccountAdmitItem> {
    let Some(list) = raw.get("requests").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .take(16)
        .filter_map(|entry| {
            let id = clean_str(entry.get("id"), 64)?;
            let device_name = clean_str(entry.get("deviceName"), 64)?;
            let platform = clean_str(entry.get("platform"), 16)?;
            let code = clean_str(entry.get("code"), 16)?;
            let fingerprint = clean_str(entry.get("fingerprint"), 64)?;
            let at = entry.get("at").and_then(Value::as_u64)?;
            let expires_at = entry.get("expiresAt").and_then(Value::as_u64)?;
            let email = clean_str(entry.get("email"), 128);
            Some(PhoneAccountAdmitItem {
                id,
                device_name,
                platform,
                email,
                code,
                fingerprint,
                at,
                expires_at,
            })
        })
        .collect()
}

pub(super) async fn get_phone_admits(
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
    let mut response = match state
        .client
        .call(json!({ "op": "phone.account.pending" }), PEN_STATUS_TIMEOUT)
        .await
    {
        Ok(raw) => json_response(
            StatusCode::OK,
            json!({ "requests": parse_phone_admits(&raw) }),
        ),
        Err(err) => pen_error_response(err),
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(super) async fn post_phone_admit_approve(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    post_phone_admit_action(state, headers, body, true).await
}

pub(super) async fn post_phone_admit_deny(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    post_phone_admit_action(state, headers, body, false).await
}

async fn post_phone_admit_action(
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
    let parsed: PhoneAdmitActionBody = match serde_json::from_slice(&bytes) {
        Ok(req) => req,
        Err(_) => {
            let mut resp = json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
            );
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            return resp;
        }
    };
    let Some(id) = validate_phone_admit_id(&parsed.id) else {
        let mut r = json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_request_id", "message": "valid phone admit request id is required" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    };
    let verified_code = if accept {
        match parsed.code.as_deref() {
            Some(raw_code) => {
                let Some(normalized) = normalize_six_digit_code(raw_code) else {
                    let mut r = json_response(
                        StatusCode::BAD_REQUEST,
                        json!({ "error": "invalid_verify_code", "message": "verification code must be 6 digits" }),
                    );
                    attach_origin_cors(&state.http_guard, &headers, &mut r);
                    return r;
                };
                Some(normalized)
            }
            None => None,
        }
    } else {
        None
    };
    // Serialize phone-admit approval/denial against logout, unbind, and account delete (P1 #4).
    let _mutation_guard = state.mutation_lock.lock().await;
    if accept {
        let status_raw = match state
            .client
            .call(json!({ "op": "account.status" }), PEN_STATUS_TIMEOUT)
            .await
        {
            Ok(v) => v,
            Err(err) => {
                let mut r = pen_error_response(err);
                attach_origin_cors(&state.http_guard, &headers, &mut r);
                return r;
            }
        };
        let still_signed_in = status_raw
            .get("signedIn")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let deleting = status_raw
            .get("deleting")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !still_signed_in || deleting {
            let mut r = json_response(
                StatusCode::CONFLICT,
                json!({ "error": "account_not_active", "message": "account is signed out or deleting" }),
            );
            attach_origin_cors(&state.http_guard, &headers, &mut r);
            return r;
        }
        if let Some(ref expected_code) = verified_code {
            let pending_raw = match state
                .client
                .call(json!({ "op": "phone.account.pending" }), PEN_STATUS_TIMEOUT)
                .await
            {
                Ok(v) => v,
                Err(err) => {
                    let mut r = pen_error_response(err);
                    attach_origin_cors(&state.http_guard, &headers, &mut r);
                    return r;
                }
            };
            let admits = parse_phone_admits(&pending_raw);
            let Some(item) = admits.into_iter().find(|entry| entry.id == id) else {
                let mut r = json_response(
                    StatusCode::NOT_FOUND,
                    json!({ "error": "request_not_found", "message": "pending phone request not found or expired" }),
                );
                attach_origin_cors(&state.http_guard, &headers, &mut r);
                return r;
            };
            let matches = normalize_six_digit_code(&item.code).is_some_and(|actual| {
                crate::http_guard::constant_time_eq(actual.as_bytes(), expected_code.as_bytes())
            });
            if !matches {
                let mut r = json_response(
                    StatusCode::CONFLICT,
                    json!({ "error": "verification_code_mismatch", "message": "verification code does not match the pending phone request" }),
                );
                attach_origin_cors(&state.http_guard, &headers, &mut r);
                return r;
            }
        }
    }
    let pen_reply = match state
        .client
        .call(
            json!({ "op": "phone.account.answer", "id": id, "accept": accept }),
            PEN_MUTATION_TIMEOUT,
        )
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let mut r = pen_error_response(err);
            attach_origin_cors(&state.http_guard, &headers, &mut r);
            return r;
        }
    };
    let answer_state = pen_reply
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("absent");
    if !accept || answer_state != "approved" {
        let mut r = json_response(StatusCode::OK, json!({ "id": id, "state": answer_state }));
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    }
    let Some(noise_pub) = clean_str(pen_reply.get("noisePub"), 64) else {
        let mut r = json_response(
            StatusCode::BAD_GATEWAY,
            json!({ "error": "invalid_pen_reply", "message": "approved phone missing noise key" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    };
    let (Some(approved_mesh_id), Some(approved_acct_gen), Some(approved_account_id)) = (
        clean_str(pen_reply.get("meshId"), 128),
        pen_reply.get("acctGen").and_then(Value::as_u64),
        clean_str(pen_reply.get("accountId"), 128),
    ) else {
        let mut r = json_response(
            StatusCode::BAD_GATEWAY,
            json!({ "error": "invalid_pen_reply", "message": "approved phone missing account or mesh epoch" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    };
    let device_name =
        clean_str(pen_reply.get("deviceName"), 64).unwrap_or_else(|| "Phone".to_owned());
    let platform = clean_str(pen_reply.get("platform"), 16).unwrap_or_else(|| "mobile".to_owned());
    let phones = state.host.as_ref().and_then(|h| h.phones()).or_else(|| {
        state
            .data_dir
            .as_deref()
            .map(|dir| std::sync::Arc::new(goat2_host_mesh::phones::Phones::load(dir)))
    });
    let Some(phones) = phones else {
        let mut r = json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "phones_unavailable", "message": "phone store is unavailable" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    };
    let check_daemon_epoch = || {
        let client = state.client.clone();
        let expected_mesh = approved_mesh_id.clone();
        let expected_gen = approved_acct_gen;
        let expected_acct = approved_account_id.clone();
        async move {
            match client
                .call(json!({ "op": "account.status" }), PEN_STATUS_TIMEOUT)
                .await
            {
                Ok(post_status) => {
                    let post_signed_in = post_status
                        .get("signedIn")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let post_deleting = post_status
                        .get("deleting")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let post_mesh = clean_str(post_status.get("meshId"), 128);
                    let post_gen = post_status.get("acctGen").and_then(Value::as_u64);
                    let post_acct = clean_str(post_status.get("accountId"), 128)
                        .or_else(|| clean_str(post_status.get("sub"), 128));
                    let mesh_ok = post_mesh.as_deref() == Some(expected_mesh.as_str());
                    // Compare monotonic acctGen strictly (fail closed) to prevent ABA logout+re-login.
                    let gen_ok = post_gen == Some(expected_gen);
                    let acct_ok = post_acct.as_deref() == Some(expected_acct.as_str());
                    post_signed_in && !post_deleting && mesh_ok && gen_ok && acct_ok
                }
                Err(_) => false,
            }
        }
    };
    let mut response = match phones
        .admit_account_phone_checked(noise_pub, device_name, platform, check_daemon_epoch)
        .await
    {
        Ok(device_id) => {
            // Final post-publish recheck: if a direct daemon logout raced the push window,
            // explicitly roll back AND check the rollback result (never swallow remove failures).
            if !check_daemon_epoch().await {
                match phones.remove(std::slice::from_ref(&device_id)).await {
                    Ok(()) => json_response(
                        StatusCode::CONFLICT,
                        json!({
                            "error": "account_changed_during_approval",
                            "message": "account or mesh changed while approving phone; rolled back"
                        }),
                    ),
                    Err(_) => json_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({
                            "error": "rollback_failed",
                            "message": "account or mesh changed during approval and rollback failed; remove the phone manually"
                        }),
                    ),
                }
            } else {
                json_response(
                    StatusCode::OK,
                    json!({ "id": id, "state": "approved", "deviceId": device_id }),
                )
            }
        }
        Err(goat2_host_mesh::phones::AccountAdmitError::EpochChanged) => json_response(
            StatusCode::CONFLICT,
            json!({
                "error": "account_changed_during_approval",
                "message": "account or mesh changed before publishing phone grant"
            }),
        ),
        Err(goat2_host_mesh::phones::AccountAdmitError::RollbackFailed) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "error": "rollback_failed",
                "message": "account or mesh changed during approval and rollback failed"
            }),
        ),
        Err(goat2_host_mesh::phones::AccountAdmitError::Full) => json_response(
            StatusCode::CONFLICT,
            json!({ "error": "phones_full", "message": "this machine lists the most phones it can" }),
        ),
        Err(goat2_host_mesh::phones::AccountAdmitError::NotSaved) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "phones_save_failed", "message": "the approved phone could not be saved" }),
        ),
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use super::super::{
        AccountHttpEnv, PenAccountClient, PenAccountError, router_with_client_and_host,
    };
    use crate::http_guard::HttpGuard;

    type PenReplyFn = Box<dyn Fn(&Value) -> Result<Value, PenAccountError> + Send + Sync>;

    struct RecordingClient {
        calls: Mutex<Vec<Value>>,
        reply: Mutex<PenReplyFn>,
    }

    impl RecordingClient {
        fn new(
            f: impl Fn(&Value) -> Result<Value, PenAccountError> + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                reply: Mutex::new(Box::new(f)),
            })
        }
    }

    #[async_trait::async_trait]
    impl PenAccountClient for RecordingClient {
        async fn call(
            &self,
            request: Value,
            _timeout: std::time::Duration,
        ) -> Result<Value, PenAccountError> {
            self.calls.lock().unwrap().push(request.clone());
            (self.reply.lock().unwrap())(&request)
        }
    }

    async fn spawn_test_server(
        client: Arc<dyn PenAccountClient>,
        data_dir: Option<PathBuf>,
        ui_token: &str,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let guard = HttpGuard::for_server(port);
        let app = router_with_client_and_host(
            client,
            data_dir,
            None,
            AccountHttpEnv::for_test(false, false, "https://auth.trygoat.ai"),
            ui_token.to_owned(),
            guard,
        );
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://127.0.0.1:{port}"), handle)
    }

    #[tokio::test]
    async fn anonymous_status_surfaces_mesh_join_and_redacts_jwt_reason() {
        let client = RecordingClient::new(|_| {
            Ok(json!({
                "signedIn": false,
                "bound": false,
                "meshJoin": {
                    "state": "pending_approval",
                    "targetMeshId": "mesh_a",
                    "requestId": "8D65 E213",
                    "queuedBy": "Mac Studio",
                    "fingerprint": "8D65 E213 933E 02A1",
                    "expiresAt": 1_770_086_400_000_i64,
                    "reason": "leaked eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ4In0.sig123456"
                }
            }))
        });
        let (base, handle) = spawn_test_server(client.clone(), None, "secret-ui-token").await;
        let http = reqwest::Client::new();
        let resp = http
            .get(format!("{base}/api/account/status"))
            .bearer_auth("secret-ui-token")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["authenticated"], false);
        assert_eq!(body["authGateRequired"], true);
        assert_eq!(body["meshJoin"]["state"], "pending_approval");
        assert_eq!(body["meshJoin"]["requestId"], "8D65 E213");
        assert_eq!(body["meshJoin"]["queuedBy"], "Mac Studio");
        assert!(!body["meshJoin"]["reason"].as_str().unwrap().contains("eyJ"));
        handle.abort();
    }

    #[tokio::test]
    async fn pending_endpoints_require_ui_token_and_strip_raw_card_fields() {
        let client = RecordingClient::new(|req| match req["op"].as_str().unwrap_or("") {
            "account.pending" => Ok(json!({
                "requests": [{
                    "id": "8D65 E213",
                    "fingerprint": "8D65 E213 933E 02A1",
                    "name": "MacBook Air",
                    "nodeId": "node_demo_001",
                    "email": "owner@trygoat.ai",
                    "at": 1_770_000_000_000_i64,
                    "expiresAt": 1_770_086_400_000_i64,
                    "card": { "signPub": "RAW-KEY" },
                    "assertion": "eyJhbGciOiJFZERTQSJ9.abc.def"
                }]
            })),
            "account.approve" | "account.deny" | "account.join.cancel" => Ok(json!({ "ok": true })),
            other => Err(PenAccountError::Refused(format!("unknown op {other}"))),
        });
        let (base, handle) = spawn_test_server(client.clone(), None, "secret-ui-token").await;
        let http = reqwest::Client::new();

        // Unauthenticated requests are rejected with 401.
        assert_eq!(
            http.get(format!("{base}/api/account/pending"))
                .send()
                .await
                .unwrap()
                .status(),
            reqwest::StatusCode::UNAUTHORIZED
        );
        for (path, payload) in [
            ("/api/account/pending/approve", r#"{"id":"8D65 E213"}"#),
            ("/api/account/pending/deny", r#"{"id":"8D65 E213"}"#),
            ("/api/account/join/cancel", "{}"),
        ] {
            let resp = http
                .post(format!("{base}{path}"))
                .header("content-type", "application/json")
                .body(payload)
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED, "{path}");
        }

        // Authenticated GET /api/account/pending strips card/assertion.
        let resp = http
            .get(format!("{base}/api/account/pending"))
            .bearer_auth("secret-ui-token")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let text = resp.text().await.unwrap();
        assert!(!text.contains("RAW-KEY"));
        assert!(!text.contains("eyJ"));
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["requests"][0]["id"], "8D65 E213");
        assert_eq!(parsed["requests"][0]["name"], "MacBook Air");

        // Authenticated approve & cancel succeed and forward Pen's `subject` field.
        let resp = http
            .post(format!("{base}/api/account/pending/approve"))
            .bearer_auth("secret-ui-token")
            .header("content-type", "application/json")
            .body(r#"{"id":"8D65 E213"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        {
            let calls = client.calls.lock().unwrap();
            let approve_call = calls
                .iter()
                .find(|c| c["op"] == "account.approve")
                .expect("account.approve call");
            assert_eq!(approve_call["subject"], "8D65 E213");
        }

        let resp = http
            .post(format!("{base}/api/account/join/cancel"))
            .bearer_auth("secret-ui-token")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        handle.abort();
    }

    #[tokio::test]
    async fn login_complete_forwards_has_host_phones_from_mesh_phones_json() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
        std::fs::write(
            dir.path().join("mesh").join("phones.json"),
            br#"{"phones":[{"id":"ph1"}]}"#,
        )
        .unwrap();

        let client = RecordingClient::new(|_| {
            Ok(json!({
                "signedIn": false,
                "meshJoin": { "state": "conflict_non_solo", "blocker": "paired_devices" }
            }))
        });
        let (base, handle) = spawn_test_server(
            client.clone(),
            Some(dir.path().to_path_buf()),
            "secret-ui-token",
        )
        .await;
        let http = reqwest::Client::new();
        let resp = http
            .post(format!("{base}/api/account/login/complete"))
            .bearer_auth("secret-ui-token")
            .header("content-type", "application/json")
            .body(r#"{"provider":"google","deviceCode":"dev_123"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let calls = client.calls.lock().unwrap();
        let complete_call = calls
            .iter()
            .find(|c| c["op"] == "account.login.complete")
            .expect("account.login.complete call");
        assert_eq!(complete_call["hasHostPhones"], true);
        handle.abort();
    }

    #[tokio::test]
    async fn phone_admit_endpoints_require_ui_token_and_persist_listed_phone_on_approve() {
        let dir = tempfile::tempdir().unwrap();
        let valid_noise_pub = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"; // 32 zero bytes in base64url
        let client = RecordingClient::new(move |req| match req["op"].as_str() {
            Some("account.status") => Ok(json!({
                "signedIn": true,
                "deleting": false,
                "meshId": "mesh_phone_1",
                "acctGen": 7,
                "accountId": "acct_phone_1"
            })),
            Some("phone.account.pending") => Ok(json!({
                "requests": [{
                    "id": "AbCdEfGhIjKlMnOp",
                    "deviceName": "Jun's iPhone",
                    "platform": "ios",
                    "email": "owner@trygoat.ai",
                    "code": "482913",
                    "fingerprint": "8D65 E213 AAAA BBBB",
                    "at": 1_760_000_000_000u64,
                    "expiresAt": 1_760_000_600_000u64,
                    "assertion": "RAW_ASSERTION_MUST_NOT_PASS",
                    "signPub": "RAW_SIGNPUB_MUST_NOT_PASS"
                }]
            })),
            Some("phone.account.answer") if req["accept"] == true => Ok(json!({
                "id": "AbCdEfGhIjKlMnOp",
                "state": "approved",
                "meshId": "mesh_phone_1",
                "acctGen": 7,
                "accountId": "acct_phone_1",
                "deviceName": "Jun's iPhone",
                "platform": "ios",
                "noisePub": valid_noise_pub,
                "email": "owner@trygoat.ai"
            })),
            Some("phone.account.answer") => Ok(json!({
                "id": "AbCdEfGhIjKlMnOp",
                "state": "denied"
            })),
            _ => Ok(json!({})),
        });
        let (base, handle) = spawn_test_server(
            client.clone(),
            Some(dir.path().to_path_buf()),
            "secret-ui-token",
        )
        .await;
        let http = reqwest::Client::new();

        // Unauthenticated requests MUST fail 401.
        for (method, path) in [
            ("GET", "/api/account/phone-admits"),
            ("POST", "/api/account/phone-admits/approve"),
            ("POST", "/api/account/phone-admits/deny"),
        ] {
            let req = if method == "GET" {
                http.get(format!("{base}{path}"))
            } else {
                http.post(format!("{base}{path}"))
                    .header("content-type", "application/json")
                    .body(r#"{"id":"AbCdEfGhIjKlMnOp"}"#)
            };
            let resp = req.send().await.unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED, "{path}");
        }

        // GET returns sanitized view without raw assertion or signPub.
        let resp = http
            .get(format!("{base}/api/account/phone-admits"))
            .bearer_auth("secret-ui-token")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let text = resp.text().await.unwrap();
        assert!(!text.contains("RAW_ASSERTION_MUST_NOT_PASS"));
        assert!(!text.contains("RAW_SIGNPUB_MUST_NOT_PASS"));
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["requests"][0]["code"], "482913");

        // Approve persists the phone into <data_dir>/mesh/phones.json (T6 listed client).
        let resp = http
            .post(format!("{base}/api/account/phone-admits/approve"))
            .bearer_auth("secret-ui-token")
            .header("content-type", "application/json")
            .body(r#"{"id":"AbCdEfGhIjKlMnOp"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let approved: Value = resp.json().await.unwrap();
        assert_eq!(approved["state"], "approved");
        assert!(approved["deviceId"].as_str().is_some_and(|s| s.len() == 26));
        assert!(goat2_host_mesh::account_join::host_has_paired_phones(
            dir.path()
        ));

        handle.abort();
    }

    #[tokio::test]
    async fn phone_admit_approve_rolls_back_phones_json_if_daemon_logs_out_or_replaces_mesh_mid_approval()
     {
        let dir = tempfile::tempdir().unwrap();
        let valid_noise_pub = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let status_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let status_calls_for_client = status_calls.clone();
        let client = RecordingClient::new(move |req| match req["op"].as_str() {
            Some("account.status") => {
                let n = status_calls_for_client.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if n == 0 {
                    Ok(json!({
                        "signedIn": true,
                        "deleting": false,
                        "meshId": "mesh_before",
                        "acctGen": 3,
                        "accountId": "acct_1"
                    }))
                } else {
                    // Direct daemon logout + re-login (ABA acctGen bump) or replaceMesh happened!
                    Ok(json!({
                        "signedIn": true,
                        "deleting": false,
                        "meshId": "mesh_before",
                        "acctGen": 4,
                        "accountId": "acct_1"
                    }))
                }
            }
            Some("phone.account.answer") => Ok(json!({
                "id": "AbCdEfGhIjKlMnOp",
                "state": "approved",
                "meshId": "mesh_before",
                "acctGen": 3,
                "accountId": "acct_1",
                "deviceName": "Jun's iPhone",
                "platform": "ios",
                "noisePub": valid_noise_pub,
                "email": "owner@trygoat.ai"
            })),
            _ => Ok(json!({})),
        });
        let (base, handle) = spawn_test_server(
            client.clone(),
            Some(dir.path().to_path_buf()),
            "secret-ui-token",
        )
        .await;
        let http = reqwest::Client::new();
        let resp = http
            .post(format!("{base}/api/account/phone-admits/approve"))
            .bearer_auth("secret-ui-token")
            .header("content-type", "application/json")
            .body(r#"{"id":"AbCdEfGhIjKlMnOp"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::CONFLICT);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["error"], "account_changed_during_approval");
        // Atomic rollback MUST leave zero persisted phones in <data_dir>/mesh/phones.json.
        assert!(!goat2_host_mesh::account_join::host_has_paired_phones(
            dir.path()
        ));
        handle.abort();
    }

    #[tokio::test]
    async fn join_qr_refresh_preserves_desktop_request_id_and_returns_rotated_qr_request_id() {
        let client = RecordingClient::new(|req| match req["op"].as_str() {
            Some("account.join.qr.refresh") => Ok(json!({
                "requestId": "desk_req_original",
                "qrRequestId": "qr_req_rotated_2",
                "targetMeshId": "mesh_1",
                "qrApproverNodeId": "node_approver_1",
                "accountId": "acct_1",
                "qrPubKeyHash": "pubhash_1",
                "qrChallenge": "challenge_rotated_2",
                "qrExpiresAt": 1_800_000_090_000_i64,
                "qrVerifyCode": "654321"
            })),
            _ => Ok(json!({})),
        });
        let (base, handle) = spawn_test_server(client, None, "secret-ui-token").await;
        let http = reqwest::Client::new();
        let resp = http
            .post(format!("{base}/api/account/join/qr-refresh"))
            .bearer_auth("secret-ui-token")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["requestId"], "desk_req_original");
        assert_eq!(body["qrRequestId"], "qr_req_rotated_2");
        assert_eq!(body["qrChallenge"], "challenge_rotated_2");
        assert_eq!(body["qrVerifyCode"], "654321");
        handle.abort();
    }

    #[tokio::test]
    async fn phone_admit_approve_verifies_optional_sas_code_and_rejects_mismatch_without_consuming()
    {
        let dir = tempfile::tempdir().unwrap();
        let valid_noise_pub = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let client = RecordingClient::new(move |req| match req["op"].as_str() {
            Some("account.status") => Ok(json!({
                "signedIn": true,
                "deleting": false,
                "meshId": "mesh_phone_sas",
                "acctGen": 9,
                "accountId": "acct_phone_sas"
            })),
            Some("phone.account.pending") => Ok(json!({
                "requests": [{
                    "id": "AbCdEfGhIjKlMnOp",
                    "deviceName": "Jun's iPhone",
                    "platform": "ios",
                    "email": "owner@trygoat.ai",
                    "code": "482913",
                    "fingerprint": "8D65 E213 AAAA BBBB",
                    "at": 1_760_000_000_000u64,
                    "expiresAt": 1_760_000_600_000u64
                }]
            })),
            Some("phone.account.answer") if req["accept"] == true => Ok(json!({
                "id": "AbCdEfGhIjKlMnOp",
                "state": "approved",
                "meshId": "mesh_phone_sas",
                "acctGen": 9,
                "accountId": "acct_phone_sas",
                "deviceName": "Jun's iPhone",
                "platform": "ios",
                "noisePub": valid_noise_pub
            })),
            _ => Ok(json!({})),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let guard = HttpGuard::for_server(port);
        let app = router_with_client_and_host(
            client.clone(),
            Some(dir.path().to_path_buf()),
            None,
            AccountHttpEnv::for_test(false, false, "https://auth.trygoat.ai"),
            "secret-ui-token".to_owned(),
            guard.clone(),
        )
        .layer(axum::middleware::from_fn_with_state(
            guard,
            crate::http_guard::middleware,
        ));
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://127.0.0.1:{port}");
        let http = reqwest::Client::builder().no_proxy().build().unwrap();

        // Malformed verify code -> 400 invalid_verify_code, never touches Pen.
        let bad_fmt = http
            .post(format!("{base}/api/account/phone-admits/approve"))
            .bearer_auth("secret-ui-token")
            .header("content-type", "application/json")
            .body(r#"{"id":"AbCdEfGhIjKlMnOp","code":"12345"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(bad_fmt.status(), reqwest::StatusCode::BAD_REQUEST);
        assert_eq!(
            bad_fmt.json::<Value>().await.unwrap()["error"],
            "invalid_verify_code"
        );

        // Unknown/expired request id when code is supplied -> 404 request_not_found.
        let missing = http
            .post(format!("{base}/api/account/phone-admits/approve"))
            .bearer_auth("secret-ui-token")
            .header("content-type", "application/json")
            .body(r#"{"id":"MissingReq123456","code":"482913"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), reqwest::StatusCode::NOT_FOUND);
        assert_eq!(
            missing.json::<Value>().await.unwrap()["error"],
            "request_not_found"
        );

        // Mismatched code -> 409 verification_code_mismatch, NEVER calls phone.account.answer, no phones persisted.
        let mismatch = http
            .post(format!("{base}/api/account/phone-admits/approve"))
            .bearer_auth("secret-ui-token")
            .header("content-type", "application/json")
            .body(r#"{"id":"AbCdEfGhIjKlMnOp","code":"000000"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(mismatch.status(), reqwest::StatusCode::CONFLICT);
        assert_eq!(
            mismatch.json::<Value>().await.unwrap()["error"],
            "verification_code_mismatch"
        );
        assert!(
            !client
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c["op"] == "phone.account.answer")
        );
        assert!(!goat2_host_mesh::account_join::host_has_paired_phones(
            dir.path()
        ));

        // Matching code (spaces tolerated) -> 200 approved and persisted.
        let ok = http
            .post(format!("{base}/api/account/phone-admits/approve"))
            .bearer_auth("secret-ui-token")
            .header("content-type", "application/json")
            .body(r#"{"id":"AbCdEfGhIjKlMnOp","code":"482 913"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), reqwest::StatusCode::OK);
        let approved: Value = ok.json().await.unwrap();
        assert_eq!(approved["state"], "approved");
        assert!(approved["deviceId"].as_str().is_some_and(|s| s.len() == 26));
        assert!(goat2_host_mesh::account_join::host_has_paired_phones(
            dir.path()
        ));

        handle.abort();
    }
}
