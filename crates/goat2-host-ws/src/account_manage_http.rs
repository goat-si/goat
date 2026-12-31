//! Account management & deletion HTTP handlers shared by local UI and owner-paired phones.
//!
//! Security & Architecture Invariants:
//! - Local UI mounts these routes behind `http_guard::middleware` AND Bearer `ui_token` verification.
//! - Paired mobile phones mount ONLY `/api/account/{status,logout,unbind,delete}` on `phone_router`
//!   behind `require_paired_phone` AND `require_owner_phone_account_access` (`Phones::session_grant`
//!   only — unlisted `account_verified` browsers are rejected — requiring `PhoneTrustLevel::Owner`
//!   plus both `settings:write` and `orchestration:operate`).
//! - `peer_router` and agent MCP / control surfaces NEVER mount these endpoints.
//! - Logout, unbind, and delete serialize under one per-`data_dir` async mutex.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    AccountHttpEnv, AccountHttpState, AccountStatusPayload, MAX_BODY_BYTES, PEN_MUTATION_TIMEOUT,
    PEN_STATUS_TIMEOUT, PenAccountClient, PenAccountError, SocketPenAccountClient,
    attach_no_store_headers, attach_origin_cors, auth_ok, build_status_payload, clean_str,
    json_response, pen_error_response, read_bounded_body, sanitize_pen_error,
};
use crate::api::WsHost;
use crate::http_guard::HttpGuard;

/// Exact confirmation phrase required by Pen (`pen/internal/daemon/account.go:712`).
pub const DELETE_ACCOUNT_CONFIRM_PHRASE: &str = "DELETE ACCOUNT";

/// Generous timeout for Pen's 6-step `account.delete` cascade (remote HTTP + 15s push revoke + peer push).
pub(super) const PEN_DELETE_TIMEOUT: Duration = Duration::from_secs(45);
const LATE_DELETION_CHECKS: u32 = 60;
const LATE_DELETION_EVERY: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_secs(10)
};

/// Pen's account.room.key may first exchange revocations with every other member (one or two
/// parallel rounds of a few seconds each).
const ROOM_KEY_TIMEOUT: Duration = Duration::from_secs(15);

static DATA_DIR_MUTATION_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<tokio::sync::Mutex<()>>>>> =
    OnceLock::new();

/// Returns a process-shared mutation mutex for `data_dir` so local UI and `phone_router`
/// serialize logout/unbind/delete against the same host state directory.
pub(super) fn mutation_lock_for_data_dir(data_dir: Option<&Path>) -> Arc<tokio::sync::Mutex<()>> {
    let Some(dir) = data_dir else {
        return Arc::new(tokio::sync::Mutex::new(()));
    };
    let key = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let map_lock = DATA_DIR_MUTATION_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut map) = map_lock.lock() else {
        return Arc::new(tokio::sync::Mutex::new(()));
    };
    map.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let created = Arc::new(tokio::sync::Mutex::new(()));
    map.insert(key, Arc::downgrade(&created));
    created
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteAccountStepPayload {
    pub step: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUnbindResponsePayload {
    pub unbound: bool,
    pub status: AccountStatusPayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountDeleteResponsePayload {
    pub deleted: bool,
    pub completed: bool,
    pub deletion_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub steps: Vec<DeleteAccountStepPayload>,
    pub partial_warnings: Vec<DeleteAccountStepPayload>,
    pub status: AccountStatusPayload,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnbindRequestBody {
    #[serde(default)]
    confirm: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteAccountRequestBody {
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    confirm_phrase: String,
    #[serde(default)]
    confirm_email: Option<String>,
    #[serde(default = "default_true")]
    disconnect_relay: bool,
}

const fn default_true() -> bool {
    true
}

pub(super) fn raw_account_object(val: &Value) -> &Value {
    val.get("account").filter(|a| a.is_object()).unwrap_or(val)
}

pub(super) fn raw_is_deleting(val: &Value) -> bool {
    raw_account_object(val)
        .get("deleting")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub(super) fn raw_extract_email(val: &Value) -> Option<String> {
    let acct_src = raw_account_object(val);
    let identities = acct_src
        .get("account_identities")
        .or_else(|| acct_src.get("identities"))
        .and_then(Value::as_array);
    clean_str(acct_src.get("email"), 254).or_else(|| {
        identities.and_then(|arr| arr.iter().find_map(|id| clean_str(id.get("email"), 254)))
    })
}

pub(super) fn raw_push_devices_count(val: &Value) -> u32 {
    let acct_src = raw_account_object(val);
    acct_src
        .get("pushDeviceIds")
        .and_then(Value::as_array)
        .and_then(|arr| u32::try_from(arr.len()).ok())
        .unwrap_or(0)
}

pub(super) fn read_deletion_hold(data_dir: Option<&Path>) -> bool {
    data_dir.is_some_and(|dir| dir.join("pen").join("account-deleted.hold").is_file())
}

pub(super) fn host_active_runs_count(host: Option<&Arc<dyn WsHost>>) -> Option<u32> {
    host.and_then(|h| h.host_status())
        .map(|s| s.admission.running.saturating_add(s.admission.waiting))
}

pub(super) fn clear_host_account_caches(state: &AccountHttpState) {
    if let Ok(mut cache) = state.redeemed_cache.lock() {
        *cache = None;
    }
    if let Ok(mut last) = state.last_seen_account_id.lock() {
        *last = None;
    }
    if let Ok(mut priors) = state.login_prior_accounts.lock() {
        priors.clear();
    }
    state.pending_handoffs.clear();
    state.shared_caches.changed();
    if let Some(dir) = &state.data_dir {
        let _ = std::fs::remove_file(dir.join("account").join("state.json"));
        let temp_web = super::shared_temp_web_sessions_for_data_dir(dir);
        let _ = temp_web.revoke_all();
        // A request to take over the Hub belongs to the fleet this computer is leaving.
        if let Err(error) = goat2_host_mesh::device_replacement::cancel(dir) {
            tracing::warn!(%error, "device replacement request not withdrawn");
        }
    }
}

/// Fail-closed check used before login, login/complete, login/handoff, redeem, logout, and unbind:
/// if Pen reports `deleting == true` (in-flight or persisted `delete_intent.json`), refuse with 409.
pub(super) async fn reject_if_deleting(state: &AccountHttpState) -> Option<Response> {
    let Ok(val) = state
        .client
        .call(json!({ "op": "account.status" }), PEN_STATUS_TIMEOUT)
        .await
    else {
        return None;
    };
    if raw_is_deleting(&val) {
        return Some(json_response(
            StatusCode::CONFLICT,
            json!({
                "error": "account_deleting",
                "message": "Account deletion is pending or in progress. Complete account deletion before signing in or changing account state."
            }),
        ));
    }
    None
}

fn parse_steps(val: &Value) -> Vec<DeleteAccountStepPayload> {
    let Some(arr) = val.get("steps").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|entry| {
            let step = clean_str(entry.get("step"), 64)?;
            let status = clean_str(entry.get("status"), 32)?;
            let detail = entry
                .get("detail")
                .and_then(Value::as_str)
                .map(sanitize_pen_error)
                .filter(|s| !s.is_empty());
            Some(DeleteAccountStepPayload {
                step,
                status,
                detail,
            })
        })
        .collect()
}

/// True ONLY when Pen's `delete_remote_account` step confirms remote deletion succeeded or was
/// already done / not configured. Explicitly false for `status == "failed"` and for the hold-file
/// abort skip (`blocked: the relay hold could not be persisted; nothing deleted`).
fn remote_delete_succeeded(steps: &[DeleteAccountStepPayload]) -> bool {
    steps
        .iter()
        .find(|s| s.step == "delete_remote_account")
        .is_some_and(|s| {
            s.status == "ok"
                || (s.status == "skipped"
                    && matches!(
                        s.detail.as_deref(),
                        Some("already deleted remotely in prior attempt")
                            | Some("no login service or account id configured")
                    ))
        })
}

fn is_in_flight_delete_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("currently being deleted") || lower.contains("deletion is in progress")
}

/// Shared status handler (no desktop bearer check; wrapped by local UI and phone routers).
pub(super) async fn handle_status_core(state: &AccountHttpState) -> Response {
    let pen_res = state
        .client
        .call(json!({ "op": "account.status" }), PEN_STATUS_TIMEOUT)
        .await;
    match pen_res {
        Ok(val) => {
            let payload = build_status_payload(state, Some(&val), None);
            if let Ok(mut last) = state.last_seen_account_id.lock() {
                *last = payload
                    .authenticated
                    .then(|| payload.account.as_ref().map(|a| a.account_id.clone()))
                    .flatten();
            }
            json_response(StatusCode::OK, payload)
        }
        Err(PenAccountError::Unavailable(msg)) if !state.env.is_auth_gate_disabled() => {
            pen_error_response(PenAccountError::Unavailable(msg))
        }
        Err(_) => json_response(StatusCode::OK, build_status_payload(state, None, None)),
    }
}

/// Shared logout handler serialized with unbind and delete.
pub(super) fn remote_self_lockout_response() -> Option<Response> {
    if goat2_host_mesh::caller_authority::origin()
        == goat2_host_mesh::caller_authority::CallerOrigin::Remote
    {
        return Some(json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": "REMOTE_SELF_LOCKOUT_BLOCKED",
                "message": "A remote caller cannot log out, unbind, or switch the account on this machine."
            }),
        ));
    }
    None
}

pub(super) async fn handle_logout_core(
    state: &AccountHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = read_bounded_body(headers, body, MAX_BODY_BYTES).await {
        return *r;
    }
    if let Some(resp) = remote_self_lockout_response() {
        return resp;
    }
    let _guard = state.mutation_lock.lock().await;
    if let Some(resp) = reject_if_deleting(state).await {
        return resp;
    }
    match state
        .client
        .call(json!({ "op": "account.logout" }), PEN_MUTATION_TIMEOUT)
        .await
    {
        Err(err) => pen_error_response(err),
        Ok(_) => {
            clear_host_account_caches(state);
            let status_val = state
                .client
                .call(json!({ "op": "account.status" }), PEN_STATUS_TIMEOUT)
                .await
                .ok();
            let payload = build_status_payload(state, status_val.as_ref(), None);
            json_response(StatusCode::OK, payload)
        }
    }
}

/// Shared mesh-unbind handler (`POST /api/account/unbind`).
pub(super) async fn handle_unbind_core(
    state: &AccountHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Response {
    let bytes = match read_bounded_body(headers, body, MAX_BODY_BYTES).await {
        Err(r) => return *r,
        Ok(b) => b,
    };
    let req = match serde_json::from_slice::<UnbindRequestBody>(&bytes) {
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
            );
        }
        Ok(r) => r,
    };
    if !req.confirm {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "confirmation_required",
                "message": "Explicit confirmation is required to unbind this mesh from your account."
            }),
        );
    }

    if let Some(resp) = remote_self_lockout_response() {
        return resp;
    }
    let _guard = state.mutation_lock.lock().await;
    if let Some(resp) = reject_if_deleting(state).await {
        return resp;
    }
    match state
        .client
        .call(json!({ "op": "account-unbind" }), PEN_MUTATION_TIMEOUT)
        .await
    {
        Err(err) => pen_error_response(err),
        Ok(_) => {
            clear_host_account_caches(state);
            let status_val = state
                .client
                .call(json!({ "op": "account.status" }), PEN_STATUS_TIMEOUT)
                .await
                .ok();
            let status = build_status_payload(state, status_val.as_ref(), None);
            json_response(
                StatusCode::OK,
                AccountUnbindResponsePayload {
                    unbound: true,
                    status,
                },
            )
        }
    }
}

/// Pen took back the access of every phone and browser. This host would list its browsers there again. A warning when
/// that could not be saved.
async fn remove_paired_browsers(state: &AccountHttpState) -> Option<DeleteAccountStepPayload> {
    let dir = state.data_dir.clone()?;
    let removed = tokio::task::spawn_blocking(move || {
        crate::chrome_bridge_ws::shared_bridge(&dir)?.remove_all()
    });
    let err = match removed.await {
        Ok(Ok(())) => return None,
        Ok(Err(err)) => err,
        Err(err) => std::io::Error::other(err),
    };
    tracing::warn!(kind = ?err.kind(), "the paired browsers were not removed with the account");
    Some(DeleteAccountStepPayload {
        step: "remove_paired_browsers".to_owned(),
        status: "failed".to_owned(),
        detail: Some(
            "The paired browsers may return when GOAT restarts. Check them in Settings then."
                .to_owned(),
        ),
    })
}

/// Pen may still finish a deletion after this host stopped waiting, and a retry then finds no account to delete.
fn clean_up_when_deleted(state: &AccountHttpState) {
    let state = state.clone();
    tokio::spawn(async move {
        for _ in 0..LATE_DELETION_CHECKS {
            {
                let _guard = state.mutation_lock.lock().await;
                let asked = json!({ "op": "account.status" });
                if let Ok(raw) = state.client.call(asked, PEN_STATUS_TIMEOUT).await {
                    let status = build_status_payload(&state, Some(&raw), None);
                    // Pen says so for as long as the deletion runs or waits for a retry. A later sign-out is none.
                    if !status.deletion_pending {
                        let bound = status.mesh_bound && !status.deletion_hold;
                        if !status.authenticated && !bound {
                            clear_host_account_caches(&state);
                            remove_paired_browsers(&state).await;
                        }
                        return;
                    }
                }
            }
            tokio::time::sleep(LATE_DELETION_EVERY).await;
        }
    });
}

/// Shared account-deletion handler (`POST /api/account/delete`).
pub(super) async fn handle_delete_core(
    state: &AccountHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Response {
    let bytes = match read_bounded_body(headers, body, MAX_BODY_BYTES).await {
        Err(r) => return *r,
        Ok(b) => b,
    };
    // Outlives the request: Pen closes the connection of the phone that asked, and then goes on.
    let state = state.clone();
    let deletion = tokio::spawn(async move { delete_account(&state, &bytes).await });
    deletion.await.unwrap_or_else(|_| {
        json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "account_deletion_status_unknown", "message": "Account deletion stopped unexpectedly. Check your account status." }),
        )
    })
}

async fn delete_account(state: &AccountHttpState, bytes: &[u8]) -> Response {
    let req = match serde_json::from_slice::<DeleteAccountRequestBody>(bytes) {
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
            );
        }
        Ok(r) => r,
    };
    if !req.confirm || req.confirm_phrase != DELETE_ACCOUNT_CONFIRM_PHRASE {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "confirmation_required",
                "message": "Type DELETE ACCOUNT and confirm permanently deleting your account."
            }),
        );
    }

    let _guard = state.mutation_lock.lock().await;
    let pre_raw = match state
        .client
        .call(json!({ "op": "account.status" }), PEN_STATUS_TIMEOUT)
        .await
    {
        Ok(v) => v,
        Err(err) => return pen_error_response(err),
    };
    let pre_status = build_status_payload(state, Some(&pre_raw), None);
    let deleting_before = pre_status.deletion_pending;
    if !pre_status.authenticated && !pre_status.mesh_bound && !deleting_before {
        return json_response(
            StatusCode::CONFLICT,
            json!({
                "error": "no_account_to_delete",
                "message": "No signed-in or bound GOAT account is present on this machine."
            }),
        );
    }
    if !deleting_before && let Some(expected_email) = raw_extract_email(&pre_raw) {
        let matched = req
            .confirm_email
            .as_deref()
            .map(str::trim)
            .is_some_and(|given| !given.is_empty() && given.eq_ignore_ascii_case(&expected_email));
        if !matched {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "error": "confirmation_email_mismatch",
                    "message": "Entered email does not match the signed-in account."
                }),
            );
        }
    }

    let pen_req = json!({
        "op": "account.delete",
        "confirm": true,
        "confirmPhrase": DELETE_ACCOUNT_CONFIRM_PHRASE,
        "deleteAccount": {
            "confirm": true,
            "confirmPhrase": DELETE_ACCOUNT_CONFIRM_PHRASE,
            "disconnectRelay": req.disconnect_relay,
        }
    });
    let pen_val = match state.client.call(pen_req, PEN_DELETE_TIMEOUT).await {
        Ok(v) => v,
        Err(PenAccountError::Unavailable(msg))
            if msg.to_ascii_lowercase().contains("timed out") =>
        {
            clean_up_when_deleted(state);
            return json_response(
                StatusCode::GATEWAY_TIMEOUT,
                json!({
                    "error": "account_deletion_timeout",
                    "inFlight": true,
                    "message": "Account deletion is taking longer than expected. Checking live account status…"
                }),
            );
        }
        Err(PenAccountError::Refused(msg)) if is_in_flight_delete_error(&msg) => {
            return json_response(
                StatusCode::CONFLICT,
                json!({
                    "error": "account_deletion_in_progress",
                    "inFlight": true,
                    "message": msg
                }),
            );
        }
        Err(err) => return pen_error_response(err),
    };

    if pen_val
        .get("needsApproval")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "confirmation_required",
                "message": "Account deletion is irreversible; confirm explicitly before deleting."
            }),
        );
    }
    let steps = parse_steps(&pen_val);
    let err_msg = pen_val
        .get("error")
        .and_then(Value::as_str)
        .map(sanitize_pen_error)
        .filter(|s| !s.is_empty());
    if steps.is_empty()
        && let Some(msg) = err_msg.as_deref()
        && is_in_flight_delete_error(msg)
    {
        return json_response(
            StatusCode::CONFLICT,
            json!({
                "error": "account_deletion_in_progress",
                "inFlight": true,
                "message": msg
            }),
        );
    }

    let completed = pen_val
        .get("completed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut partial_warnings: Vec<DeleteAccountStepPayload> = steps
        .iter()
        .filter(|s| s.status == "failed")
        .cloned()
        .collect();

    // Always re-read live Pen account.status directly — never fall back to anonymous 200 on error.
    let post_raw = match state
        .client
        .call(json!({ "op": "account.status" }), PEN_STATUS_TIMEOUT)
        .await
    {
        Ok(v) => v,
        Err(_) => {
            clean_up_when_deleted(state);
            return json_response(
                StatusCode::GATEWAY_TIMEOUT,
                json!({
                    "error": "account_deletion_status_unknown",
                    "inFlight": true,
                    "message": "Account deletion ran, but live status could not be confirmed yet. Checking status…",
                    "steps": steps,
                }),
            );
        }
    };
    let post_status = build_status_payload(state, Some(&post_raw), None);
    let remote_ok = remote_delete_succeeded(&steps);

    if post_status.deletion_pending {
        return json_response(
            StatusCode::BAD_GATEWAY,
            AccountDeleteResponsePayload {
                deleted: false,
                completed: false,
                deletion_pending: true,
                error: Some("account_deletion_incomplete".to_owned()),
                message: err_msg.or_else(|| {
                    Some(
                        "Cloud account deletion did not finish. Retry to complete deletion."
                            .to_owned(),
                    )
                }),
                steps,
                partial_warnings,
                status: post_status,
            },
        );
    }

    if !post_status.authenticated && remote_ok {
        clear_host_account_caches(state);
        partial_warnings.extend(remove_paired_browsers(state).await);
        return json_response(
            StatusCode::OK,
            AccountDeleteResponsePayload {
                deleted: true,
                completed,
                deletion_pending: false,
                error: None,
                message: if partial_warnings.is_empty() {
                    Some("Your GOAT account has been permanently deleted.".to_owned())
                } else {
                    err_msg.or_else(|| {
                        Some(
                            "Your GOAT account has been deleted, with local cleanup warnings."
                                .to_owned(),
                        )
                    })
                },
                steps,
                partial_warnings,
                status: post_status,
            },
        );
    }

    if !remote_ok && (post_status.authenticated || post_status.mesh_bound) {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            AccountDeleteResponsePayload {
                deleted: false,
                completed: false,
                deletion_pending: false,
                error: Some("account_deletion_blocked".to_owned()),
                message: err_msg.or_else(|| {
                    Some(
                        "Could not start account deletion on this machine; nothing was deleted."
                            .to_owned(),
                    )
                }),
                steps,
                partial_warnings,
                status: post_status,
            },
        );
    }

    json_response(
        StatusCode::BAD_GATEWAY,
        AccountDeleteResponsePayload {
            deleted: false,
            completed: false,
            deletion_pending: false,
            error: Some("account_deletion_incomplete".to_owned()),
            message: err_msg.or_else(|| {
                Some(
                    "Account deletion returned an unexpected state. Refresh status to inspect."
                        .to_owned(),
                )
            }),
            steps,
            partial_warnings,
            status: post_status,
        },
    )
}

/// Local-UI wrapper for `POST /api/account/unbind` (Bearer `ui_token` + CORS).
pub(super) async fn post_unbind_local(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        handle_unbind_core(&state, &headers, body).await
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

/// Local-UI wrapper for `POST /api/account/delete` (Bearer `ui_token` + CORS).
pub(super) async fn post_delete_local(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        handle_delete_core(&state, &headers, body).await
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

async fn phone_get_status(State(state): State<AccountHttpState>) -> Response {
    handle_status_core(&state).await
}

async fn phone_post_logout(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    goat2_host_mesh::caller_authority::with_origin(
        goat2_host_mesh::caller_authority::CallerOrigin::Remote,
        handle_logout_core(&state, &headers, body),
    )
    .await
}

async fn phone_post_unbind(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    goat2_host_mesh::caller_authority::with_origin(
        goat2_host_mesh::caller_authority::CallerOrigin::Remote,
        handle_unbind_core(&state, &headers, body),
    )
    .await
}

async fn phone_post_delete(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    handle_delete_core(&state, &headers, body).await
}

/// Returns the 32-byte E2EE `pen-account-room-v1` room key strictly over an already-admitted
/// listed-phone Noise_IK session (never over public HTTP, `auth.trygoat.ai`, or unlisted
/// `account_verified` web sessions). Pen refuses a phone revoked mesh-wide after it was paired here
/// (403 `phone_revoked`) and, on a multi-member mesh, answers 503 `revocation_sync_required` while it
/// cannot confirm every other member's revocations.
async fn phone_get_room_key(
    State(state): State<AccountHttpState>,
    verified: Option<axum::Extension<crate::ws::phone::VerifiedOwnerPhone>>,
) -> Response {
    let Some(axum::Extension(phone)) = verified else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({ "error": "owner_phone_pairing_required", "message": "Account room key requires a listed owner phone pairing." }),
        );
    };
    let unavailable = || {
        json_response(
            StatusCode::BAD_GATEWAY,
            json!({ "error": "room_key_unavailable", "message": "account room key unavailable" }),
        )
    };
    match state
        .client
        .call(
            json!({
                "op": "account.room.key",
                "callerNoisePub": phone.noise_pub,
                "callerPairedAt": phone.paired_at,
            }),
            ROOM_KEY_TIMEOUT,
        )
        .await
    {
        Ok(raw) => {
            let (Some(account_id), Some(mesh_id), Some(room_key)) = (
                clean_str(raw.get("accountId"), 128),
                clean_str(raw.get("meshId"), 128),
                clean_str(raw.get("roomKey"), 64),
            ) else {
                return unavailable();
            };
            let Some(epoch) = raw.get("epoch").and_then(Value::as_u64).filter(|e| *e > 0) else {
                return unavailable();
            };
            let relay_url = clean_str(raw.get("relayUrl"), 256);
            json_response(
                StatusCode::OK,
                json!({
                    "accountId": account_id,
                    "meshId": mesh_id,
                    "epoch": epoch,
                    "roomKey": room_key,
                    "relayUrl": relay_url,
                }),
            )
        }
        Err(PenAccountError::Refused(msg)) if msg.contains("phone_revoked") => json_response(
            StatusCode::FORBIDDEN,
            json!({ "error": "phone_revoked", "message": "This phone was removed from the account's machines." }),
        ),
        Err(PenAccountError::Refused(msg)) if msg.contains("revocation_sync_required") => {
            json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "error": "revocation_sync_required", "message": "Not every machine of the account could be reached; try again when they are online." }),
            )
        }
        Err(err) => pen_error_response(err),
    }
}

/// Owner-paired phone router for `/api/account/{status,logout,unbind,delete,room-key}` over Pen streams.
/// Caller MUST wrap this router with `require_paired_phone` AND `require_owner_phone_account_access`.
pub fn phone_account_router(data_dir: PathBuf, host: Option<Arc<dyn WsHost>>) -> Router {
    phone_account_router_with_client(
        Arc::new(SocketPenAccountClient::new(data_dir.clone())),
        Some(data_dir),
        AccountHttpEnv::from_process_env(),
        host,
    )
}

pub fn phone_account_router_with_client(
    client: Arc<dyn PenAccountClient>,
    data_dir: Option<PathBuf>,
    env: AccountHttpEnv,
    host: Option<Arc<dyn WsHost>>,
) -> Router {
    let state =
        AccountHttpState::new_for_phone(client, data_dir, env, host, HttpGuard::for_server(0));
    Router::new()
        .route("/api/account/status", get(phone_get_status))
        .route("/api/account/room-key", get(phone_get_room_key))
        .route("/api/account/logout", post(phone_post_logout))
        .route("/api/account/unbind", post(phone_post_unbind))
        .route("/api/account/delete", post(phone_post_delete))
        .route(
            "/api/account/phone/bind-sign-key",
            post(super::qr_http::phone_post_bind_sign_key),
        )
        .route(
            "/api/account/qr/mesh-join/inspect",
            post(super::qr_http::phone_post_qr_mesh_join_inspect),
        )
        .route(
            "/api/account/qr/mesh-join/approve",
            post(super::qr_http::phone_post_qr_mesh_join_approve),
        )
        .route(
            "/api/account/devices/revoke",
            post(super::qr_http::phone_post_devices_revoke),
        )
        .route(
            "/api/account/web-sessions",
            get(super::qr_http::phone_get_web_sessions),
        )
        .route(
            "/api/account/web-sessions/revoke",
            post(super::qr_http::phone_post_web_sessions_revoke),
        )
        .with_state(state)
}

#[cfg(test)]
mod room_key_tests {
    use super::*;
    use crate::ws::phone::VerifiedOwnerPhone;

    type Reply = Box<dyn Fn(&Value) -> Result<Value, PenAccountError> + Send + Sync>;

    struct Fake {
        calls: Mutex<Vec<Value>>,
        reply: Reply,
    }

    #[async_trait::async_trait]
    impl PenAccountClient for Fake {
        async fn call(&self, request: Value, _t: Duration) -> Result<Value, PenAccountError> {
            self.calls.lock().unwrap().push(request.clone());
            (self.reply)(&request)
        }
    }

    async fn get_room_key(
        reply: Reply,
        phone: Option<VerifiedOwnerPhone>,
    ) -> (reqwest::StatusCode, Value, Vec<Value>) {
        let fake = Arc::new(Fake {
            calls: Mutex::new(Vec::new()),
            reply,
        });
        let mut app = phone_account_router_with_client(
            fake.clone(),
            None,
            AccountHttpEnv::for_test(false, false, "https://auth.trygoat.ai"),
            None,
        );
        if let Some(phone) = phone {
            app = app.layer(axum::Extension(phone));
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let resp = reqwest::get(format!("http://127.0.0.1:{port}/api/account/room-key"))
            .await
            .unwrap();
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        server.abort();
        let calls = fake.calls.lock().unwrap().clone();
        (status, body, calls)
    }

    fn owner() -> Option<VerifiedOwnerPhone> {
        Some(VerifiedOwnerPhone {
            phone_id: "phone_test_00000000000001".into(),
            noise_pub: "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY".into(),
            paired_at: "2026-11-30T09:00:00Z".into(),
        })
    }

    #[tokio::test]
    async fn room_key_forwards_the_verified_phone_and_maps_mesh_revocation() {
        let (status, body, calls) = get_room_key(
            Box::new(|_| {
                Ok(json!({ "accountId": "acct", "meshId": "mesh", "epoch": 3, "roomKey": "k".repeat(43), "relayUrl": "wss://r" }))
            }),
            owner(),
        )
        .await;
        assert_eq!(status, reqwest::StatusCode::OK);
        assert_eq!(body["epoch"], 3);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["op"], "account.room.key");
        assert_eq!(calls[0]["callerNoisePub"], owner().unwrap().noise_pub);
        assert_eq!(calls[0]["callerPairedAt"], "2026-11-30T09:00:00Z");

        let (status, body, _) = get_room_key(
            Box::new(|_| Err(PenAccountError::Refused("phone_revoked".into()))),
            owner(),
        )
        .await;
        assert_eq!(status, reqwest::StatusCode::FORBIDDEN);
        assert_eq!(body["error"], "phone_revoked");

        let (status, body, _) = get_room_key(
            Box::new(|_| Err(PenAccountError::Refused("revocation_sync_required".into()))),
            owner(),
        )
        .await;
        assert_eq!(status, reqwest::StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "revocation_sync_required");

        // A key without an epoch (an older Pen) is not handed out.
        let (status, _, _) = get_room_key(
            Box::new(|_| Ok(json!({ "accountId": "acct", "meshId": "mesh", "roomKey": "k" }))),
            owner(),
        )
        .await;
        assert_eq!(status, reqwest::StatusCode::BAD_GATEWAY);

        // Without the owner pairing the middleware attaches, Pen is never asked.
        let (status, _, calls) = get_room_key(Box::new(|_| Ok(json!({}))), None).await;
        assert_eq!(status, reqwest::StatusCode::FORBIDDEN);
        assert!(calls.is_empty());
    }
}
