//! Local-UI routes for recovering an account on a new computer: the denials in force on this machine and clearing one,
//! and making this machine's mesh the account's fleet.
//!
//! Mounted on the local UI router only, never on `phone_account_router`: a denial and a fleet reset decide which machines
//! hold the account, so they stay with the person at this machine. Answers never carry a key, and the recovery code is
//! passed to Pen and kept nowhere.

use goat2_contracts::{AccountJoinDenial, FleetResetDisplaced};

use super::*;

/// The sign-in intent Pen keeps apart from ordinary sign-ins.
pub(super) const INTENT_FLEET_RESET: &str = "fleet_reset";
/// What the person types to replace the account's fleet; Pen and the login service ask for it too.
const CONFIRM_PHRASE: &str = "RESET FLEET";
/// The code for a reset whose outcome is not known here.
const ANSWER_LOST: &str = "fleet_reset_answer_lost";
/// Most denials listed (Pen keeps as many as it was given).
const MAX_DENIALS: usize = 64;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClearDenialBody {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FleetResetBody {
    provider: String,
    device_code: String,
    #[serde(default)]
    confirm_phrase: String,
    #[serde(default)]
    recovery_code: Option<String>,
    #[serde(default)]
    login_url: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    interval: Option<u64>,
}

/// The HTTP status of a code Pen answers a fleet reset with; `None` for a code this host does not know.
pub(super) fn fleet_reset_status(code: &str) -> Option<StatusCode> {
    Some(match code {
        "reset_intent_required" | "recovery_code_required" | "invalid_recovery_code" => {
            StatusCode::FORBIDDEN
        }
        "mesh_mismatch"
        | "assertion_stale"
        | "reset_applied_sign_in_again"
        | "fleet_reset_blocked"
        | "fleet_reset_sign_in"
        | "fleet_reset_bind_pending" => StatusCode::CONFLICT,
        // The person has not confirmed the sign-in yet: the same request asks again.
        "fleet_reset_waiting" => StatusCode::PRECONDITION_REQUIRED,
        "fleet_reset_rate_limited" | "recovery_code_rate_limited" => StatusCode::TOO_MANY_REQUESTS,
        ANSWER_LOST => StatusCode::BAD_GATEWAY,
        _ => return None,
    })
}

/// The answer when Pen is too old for a fleet reset.
pub(super) fn unsupported() -> Response {
    json_response(
        StatusCode::NOT_IMPLEMENTED,
        json!({
            "error": "fleet_reset_unsupported",
            "message": "Update GOAT on this machine to reset the account's fleet."
        }),
    )
}

fn unknown_op(err: &PenAccountError) -> bool {
    matches!(err, PenAccountError::Refused(m) if m.starts_with("unknown op"))
}

pub(super) fn extract_displaced(raw: &Value) -> Option<FleetResetDisplaced> {
    let d = manage::raw_account_object(raw)
        .get("fleetResetDisplaced")
        .filter(|v| v.is_object())?;
    Some(FleetResetDisplaced {
        displaced_at_ms: d.get("displacedAtMs").and_then(Value::as_i64)?,
        actor_node_name: clean_str(d.get("actorNodeName"), 256).unwrap_or_default(),
    })
}

fn bad_request(error: &str, message: &str) -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({ "error": error, "message": message }),
    )
}

/// The checks every route here starts with, and its body: a caller at this machine with the UI token.
async fn admitted(
    state: &AccountHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Result<axum::body::Bytes, Response> {
    if let Some(resp) = manage::remote_self_lockout_response() {
        return Err(resp);
    }
    if !auth_ok(headers, &state.ui_token) {
        return Err(json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "unauthorized", "message": "missing or invalid bearer token" }),
        ));
    }
    read_bounded_body(headers, body, MAX_BODY_BYTES)
        .await
        .map_err(|r| *r)
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, Box<Response>> {
    serde_json::from_slice(bytes).map_err(|_| {
        Box::new(bad_request(
            "invalid_json",
            "request body must be valid JSON",
        ))
    })
}

fn finish(
    state: &AccountHttpState,
    headers: &HeaderMap,
    r: Result<Response, Response>,
) -> Response {
    let mut resp = r.unwrap_or_else(|e| e);
    attach_origin_cors(&state.http_guard, headers, &mut resp);
    resp
}

pub(super) async fn get_denied(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
) -> Response {
    let out = denied(&state, &headers).await;
    finish(&state, &headers, out)
}

async fn denied(state: &AccountHttpState, headers: &HeaderMap) -> Result<Response, Response> {
    admitted(state, headers, Body::empty()).await?;
    let val = state
        .client
        .call(json!({ "op": "account.denied" }), PEN_STATUS_TIMEOUT)
        .await;
    let val = match val {
        Ok(v) => v,
        // An older Pen lists none.
        Err(e) if unknown_op(&e) => json!({}),
        Err(e) => return Err(pen_error_response(e)),
    };
    let denied: Vec<AccountJoinDenial> = val
        .get("denied")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .take(MAX_DENIALS)
        .filter_map(|d| {
            // Member by member: whatever else Pen says of a denial stays here.
            serde_json::from_value(json!({
                "id": d.get("id")?,
                "fingerprint": d.get("fingerprint")?,
                "name": clean_str(d.get("name"), 128).unwrap_or_default(),
                "deniedUntilMs": d.get("deniedUntilMs")?,
                "strikes": d.get("strikes")?,
            }))
            .ok()
        })
        .collect();
    Ok(json_response(StatusCode::OK, json!({ "denied": denied })))
}

pub(super) async fn post_denied_clear(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let out = clear_denial(&state, &headers, body).await;
    finish(&state, &headers, out)
}

async fn clear_denial(
    state: &AccountHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, Response> {
    let bytes = admitted(state, headers, body).await?;
    let req: ClearDenialBody = parse(&bytes).map_err(|r| *r)?;
    let id = req.id.trim();
    let hex = id.bytes().filter(u8::is_ascii_hexdigit).count();
    if !matches!(hex, 8 | 40) || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b' ') {
        return Err(bad_request(
            "invalid_request_id",
            "the id or the full fingerprint of a denial is required",
        ));
    }
    let op = json!({ "op": "account.undeny", "subject": id });
    match state.client.call(op, PEN_MUTATION_TIMEOUT).await {
        Ok(v) => {
            let cleared = v.get("cleared").and_then(Value::as_bool).unwrap_or(false);
            Ok(json_response(
                StatusCode::OK,
                json!({ "id": id, "cleared": cleared }),
            ))
        }
        Err(e) => Err(pen_error_response(e)),
    }
}

pub(super) async fn post_fleet_reset(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let out = fleet_reset(&state, &headers, body).await;
    finish(&state, &headers, out)
}

/// Finishes a sign-in started with the reset intent. The account mutation lock is not held while Pen works: a sign-out
/// must be able to end a reset that hangs, and Pen itself lets the sign-out win.
async fn fleet_reset(
    state: &AccountHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, Response> {
    let bytes = admitted(state, headers, body).await?;
    let req: FleetResetBody = parse(&bytes).map_err(|r| *r)?;
    if req.confirm_phrase.trim() != CONFIRM_PHRASE {
        return Err(bad_request(
            "confirmation_required",
            "Type RESET FLEET to replace the account's fleet.",
        ));
    }
    let provider = validate_provider(&req.provider, &state.env).map_err(|r| *r)?;
    let printable = |s: &str, max| s.len() <= max && !s.chars().any(char::is_control);
    let device_code = req.device_code.trim();
    if device_code.is_empty() || !printable(device_code, 512) {
        return Err(bad_request("invalid_device_code", "deviceCode is required"));
    }
    let recovery_code = req.recovery_code.as_deref().unwrap_or_default().trim();
    if !printable(recovery_code, 128) {
        return Err(bad_request(
            "invalid_recovery_code",
            "The recovery code is not valid.",
        ));
    }
    let login_url = match req.login_url.as_deref().filter(|u| !u.trim().is_empty()) {
        Some(raw) => {
            validate_login_url(raw).map_err(|msg| bad_request("invalid_login_url", msg))?
        }
        None => state.env.resolved_default_login_url(),
    };
    if let Some(r) = manage::reject_if_deleting(state).await {
        return Err(r);
    }
    let within =
        |v: Option<u64>, max, default| v.filter(|n| (1..=max).contains(n)).unwrap_or(default);
    let mut op = json!({
        "op": "account.fleet.reset.complete",
        "provider": provider,
        "loginUrl": login_url,
        "deviceCode": device_code,
        "expiresIn": within(req.expires_in, 3600, 600),
        "interval": within(req.interval, 30, 2),
        "confirmPhrase": CONFIRM_PHRASE,
    });
    if !recovery_code.is_empty() {
        op["recoveryCode"] = json!(recovery_code);
    }
    match state.client.call(op, PEN_LOGIN_COMPLETE_TIMEOUT).await {
        Ok(val) => {
            let payload = build_status_payload(state, Some(&val), Some(&login_url));
            if let Ok(mut cache) = state.redeemed_cache.lock() {
                *cache = None;
            }
            if let Ok(mut last) = state.last_seen_account_id.lock() {
                *last = payload
                    .account
                    .as_ref()
                    .filter(|_| payload.authenticated)
                    .map(|a| a.account_id.clone());
            }
            if let Ok(mut priors) = state.login_prior_accounts.lock() {
                priors.remove(device_code);
            }
            Ok(json_response(StatusCode::OK, payload))
        }
        Err(e) if unknown_op(&e) => Err(unsupported()),
        // Pen was asked and its answer did not arrive: the fleet may have changed.
        Err(PenAccountError::Protocol(_)) => Err(answer_lost()),
        Err(PenAccountError::Unavailable(m)) if m != PEN_NOT_RUNNING => Err(answer_lost()),
        Err(e) => Err(pen_error_response(e)),
    }
}

fn answer_lost() -> Response {
    json_response(
        StatusCode::BAD_GATEWAY,
        json!({
            "error": ANSWER_LOST,
            "message": "Pen's answer was lost, so the fleet may have changed already. Start the reset again to finish."
        }),
    )
}
