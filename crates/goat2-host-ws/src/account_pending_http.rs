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
#[path = "account_pending_http/tests.rs"]
mod tests;
