//! Account login and redemption HTTP handlers.

use super::*;

pub(super) async fn get_status(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
) -> Response {
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        manage::handle_status_core(&state).await
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

pub(super) fn validate_provider(
    raw: &str,
    env: &AccountHttpEnv,
) -> Result<&'static str, Box<Response>> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "google" => Ok("google"),
        "github" => {
            if !env.is_github_enabled() {
                return Err(Box::new(json_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    json!({
                        "error": "oauth_provider_not_configured",
                        "message": "GitHub sign-in is not configured on this host."
                    }),
                )));
            }
            Ok("github")
        }
        _ => Err(Box::new(json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "unsupported_provider",
                "message": "Supported providers are google and github."
            }),
        ))),
    }
}

fn cancelled_start(state: &AccountHttpState, headers: &HeaderMap) -> Response {
    let mut response = json_response(
        StatusCode::CONFLICT,
        json!({
            "error": "sign_in_cancelled", "message": "Sign-in cancelled by sign-out."
        }),
    );
    attach_origin_cors(&state.http_guard, headers, &mut response);
    response
}

pub(super) async fn post_login(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Some(resp) = super::manage::remote_self_lockout_response() {
        return resp;
    }
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
            Err(r) => *r,
            Ok(bytes) => match serde_json::from_slice::<LoginRequestBody>(&bytes) {
                Err(_) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
                ),
                Ok(req) => match validate_provider(&req.provider, &state.env) {
                    Err(r) => *r,
                    Ok(provider) => {
                        let login_url = match req.login_url.as_deref() {
                            Some(raw) if !raw.trim().is_empty() => match validate_login_url(raw) {
                                Ok(u) => u,
                                Err(msg) => {
                                    let mut r = json_response(
                                        StatusCode::BAD_REQUEST,
                                        json!({ "error": "invalid_login_url", "message": msg }),
                                    );
                                    attach_origin_cors(&state.http_guard, &headers, &mut r);
                                    return r;
                                }
                            },
                            _ => state.env.resolved_default_login_url(),
                        };
                        let reset = match req.intent.as_deref().map(str::trim) {
                            None | Some("" | "login") => false,
                            Some(recovery_http::INTENT_FLEET_RESET) => true,
                            Some(_) => {
                                let mut r = json_response(
                                    StatusCode::BAD_REQUEST,
                                    json!({
                                        "error": "invalid_intent",
                                        "message": "intent must be login or fleet_reset"
                                    }),
                                );
                                attach_origin_cors(&state.http_guard, &headers, &mut r);
                                return r;
                            }
                        };
                        let local_callback_origin = match req.local_callback_origin.as_deref() {
                            Some(raw) if !raw.trim().is_empty() => {
                                match oauth_handoff::validate_local_callback_origin(raw) {
                                    Ok(origin) => Some(origin),
                                    Err(msg) => {
                                        let mut r = json_response(
                                            StatusCode::BAD_REQUEST,
                                            json!({
                                                "error": "invalid_local_callback_origin",
                                                "message": msg
                                            }),
                                        );
                                        attach_origin_cors(&state.http_guard, &headers, &mut r);
                                        return r;
                                    }
                                }
                            }
                            _ => None,
                        };
                        let generation = state.pending_handoffs.generation();
                        if let Some(mut r) = manage::reject_if_deleting(&state).await {
                            attach_origin_cors(&state.http_guard, &headers, &mut r);
                            return r;
                        }
                        if generation != state.pending_handoffs.generation() {
                            return cancelled_start(&state, &headers);
                        }
                        // Reserved last, just before Pen: a refused or invalid request never spends a start (#5588).
                        let reserved_at = std::time::Instant::now();
                        if let Err(retry_after) = state.login_starts.try_reserve(reserved_at) {
                            let mut r = login_start_throttled(retry_after);
                            attach_origin_cors(&state.http_guard, &headers, &mut r);
                            return r;
                        }
                        let mut pen_req = json!({
                            "op": "account.login",
                            "provider": provider,
                            "loginUrl": login_url,
                            "wait": false,
                        });
                        if reset {
                            pen_req["intent"] = json!(recovery_http::INTENT_FLEET_RESET);
                        }
                        match state.client.call(pen_req, PEN_MUTATION_TIMEOUT).await {
                            Err(err) => {
                                if matches!(err, PenAccountError::Unavailable(_)) {
                                    state.login_starts.release(reserved_at);
                                }
                                pen_error_response(err)
                            }
                            // A Pen that knows nothing of the intent started an ordinary sign-in, which could join the
                            // old fleet: its code is dropped here.
                            Ok(val)
                                if reset
                                    && val.get("intent").and_then(Value::as_str)
                                        != Some(recovery_http::INTENT_FLEET_RESET) =>
                            {
                                recovery_http::unsupported()
                            }
                            Ok(val) => {
                                let device_code = clean_str(val.get("deviceCode"), 512);
                                let user_code = clean_str(val.get("userCode"), 64);
                                let verification_uri = clean_str(val.get("verificationUri"), 512)
                                    .filter(|u| {
                                        url::Url::parse(u)
                                            .is_ok_and(|p| matches!(p.scheme(), "https" | "http"))
                                    });
                                match (device_code, user_code, verification_uri) {
                                    (
                                        Some(device_code),
                                        Some(user_code),
                                        Some(verification_uri),
                                    ) => {
                                        let now_ms = SystemTime::now()
                                            .duration_since(UNIX_EPOCH)
                                            .map(|d| d.as_millis() as i64)
                                            .unwrap_or(0);
                                        let explicit_expires_in = val
                                            .get("expiresIn")
                                            .or_else(|| val.get("expiresInSec"))
                                            .and_then(Value::as_i64)
                                            .filter(|&s| s > 0);
                                        let (expires_at_ms, expires_in_sec) = if let Some(secs) =
                                            explicit_expires_in
                                        {
                                            (now_ms.saturating_add(secs.saturating_mul(1000)), secs)
                                        } else if let Some(raw_exp) = val
                                            .get("expiresAtMs")
                                            .or_else(|| val.get("expiresAt"))
                                            .and_then(Value::as_i64)
                                            .filter(|&v| v > 0)
                                        {
                                            let ms = if raw_exp < 10_000_000_000 {
                                                raw_exp.saturating_mul(1000)
                                            } else {
                                                raw_exp
                                            };
                                            let secs =
                                                ((ms.saturating_sub(now_ms)) / 1000).clamp(1, 3600);
                                            (ms, secs)
                                        } else {
                                            (now_ms.saturating_add(600_000), 600)
                                        };
                                        let interval_sec = val
                                            .get("intervalSec")
                                            .or_else(|| val.get("interval"))
                                            .and_then(Value::as_u64)
                                            .and_then(|n| u32::try_from(n).ok())
                                            .filter(|&n| n > 0)
                                            .unwrap_or(5);
                                        let resp_provider = clean_str(val.get("provider"), 32)
                                            .map(|p| p.to_ascii_lowercase())
                                            .unwrap_or_else(|| provider.to_owned());
                                        let handoff_nonce = oauth_handoff::generate_handoff_nonce();
                                        // A reset always goes through the service's own page, where the person confirms it.
                                        let direct_oauth_url = local_callback_origin
                                            .as_deref()
                                            .filter(|_| !reset)
                                            .and_then(|origin| {
                                                oauth_handoff::build_direct_oauth_url(
                                                    &login_url,
                                                    &resp_provider,
                                                    &user_code,
                                                    origin,
                                                    &handoff_nonce,
                                                )
                                            });
                                        // Do not let a late start put a nonce back after logout cleared this directory.
                                        let _account = state.mutation_lock.lock().await;
                                        if state.pending_handoffs.generation() != generation {
                                            return cancelled_start(&state, &headers);
                                        }
                                        let prior_account = state
                                            .last_seen_account_id
                                            .lock()
                                            .ok()
                                            .and_then(|g| g.clone());
                                        if let Ok(mut priors) = state.login_prior_accounts.lock() {
                                            if priors.len() >= 16 {
                                                priors.clear();
                                            }
                                            priors.insert(device_code.clone(), prior_account);
                                        }
                                        // A handoff completes an ordinary sign-in, so a reset leaves none.
                                        if !reset {
                                            state.pending_handoffs.insert(
                                                oauth_handoff::PendingHandoff {
                                                    nonce: handoff_nonce,
                                                    desktop: oauth_handoff::desktop_origin(
                                                        &headers,
                                                    ),
                                                    device_code: device_code.clone(),
                                                    provider: resp_provider.clone(),
                                                    login_url: login_url.clone(),
                                                    expires_at_ms,
                                                },
                                                now_ms,
                                            );
                                        }
                                        json_response(
                                            StatusCode::OK,
                                            AccountLoginStartPayload {
                                                provider: resp_provider,
                                                device_code,
                                                user_code,
                                                verification_uri,
                                                expires_at_ms,
                                                expires_in_sec: Some(expires_in_sec),
                                                interval_sec,
                                                direct_oauth_url,
                                                intent: reset.then(|| {
                                                    recovery_http::INTENT_FLEET_RESET.to_owned()
                                                }),
                                            },
                                        )
                                    }
                                    _ => json_response(
                                        StatusCode::BAD_GATEWAY,
                                        json!({
                                            "error": "incomplete_device_flow",
                                            "message": "Pen did not return a complete device authorization flow."
                                        }),
                                    ),
                                }
                            }
                        }
                    }
                },
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

pub(super) async fn post_login_complete(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Some(resp) = super::manage::remote_self_lockout_response() {
        return resp;
    }
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
            Err(r) => *r,
            Ok(bytes) => match serde_json::from_slice::<LoginCompleteRequestBody>(&bytes) {
                Err(_) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
                ),
                Ok(req) => match validate_provider(&req.provider, &state.env) {
                    Err(r) => *r,
                    Ok(provider) => {
                        let device_code = req.device_code.trim();
                        if device_code.is_empty()
                            || device_code.len() > 512
                            || device_code.chars().any(char::is_control)
                        {
                            let mut r = json_response(
                                StatusCode::BAD_REQUEST,
                                json!({
                                    "error": "invalid_device_code",
                                    "message": "deviceCode is required"
                                }),
                            );
                            attach_origin_cors(&state.http_guard, &headers, &mut r);
                            return r;
                        }
                        let login_url = match req.login_url.as_deref() {
                            Some(raw) if !raw.trim().is_empty() => match validate_login_url(raw) {
                                Ok(u) => u,
                                Err(msg) => {
                                    let mut r = json_response(
                                        StatusCode::BAD_REQUEST,
                                        json!({ "error": "invalid_login_url", "message": msg }),
                                    );
                                    attach_origin_cors(&state.http_guard, &headers, &mut r);
                                    return r;
                                }
                            },
                            _ => state.env.resolved_default_login_url(),
                        };
                        let expires_in = req
                            .expires_in
                            .filter(|&secs| secs > 0 && secs <= 3600)
                            .unwrap_or(600);
                        let interval = req
                            .interval
                            .filter(|&secs| secs > 0 && secs <= 30)
                            .unwrap_or(2);
                        if let Some(mut r) = manage::reject_if_deleting(&state).await {
                            attach_origin_cors(&state.http_guard, &headers, &mut r);
                            return r;
                        }
                        let pen_req = json!({
                            "op": "account.login.complete",
                            "provider": provider,
                            "deviceCode": device_code,
                            "loginUrl": login_url,
                            "expiresIn": expires_in,
                            "interval": interval,
                            "hasHostPhones": pending_http::host_has_paired_phones_flag(state.data_dir.as_deref()),
                        });
                        let prior_account_id = state
                            .login_prior_accounts
                            .lock()
                            .ok()
                            .and_then(|g| g.get(device_code).cloned())
                            .flatten();
                        match state.client.call(pen_req, PEN_LOGIN_COMPLETE_TIMEOUT).await {
                            Err(err) => {
                                // Only recover via account.status on transient timeout/already-consumed
                                // races — never swallow explicit denial/conflict/other-mesh errors or
                                // return a pre-existing signed-in Account A when Account B failed.
                                let recoverable = match &err {
                                    PenAccountError::Unavailable(_) => true,
                                    PenAccountError::Refused(msg) => {
                                        let lower = msg.to_ascii_lowercase();
                                        !lower.contains("denied")
                                            && !lower.contains("other mesh")
                                            && !lower.contains("deleting")
                                            && !lower.contains("conflict")
                                    }
                                    PenAccountError::Coded { .. }
                                    | PenAccountError::Protocol(_) => false,
                                };
                                if recoverable
                                    && let Ok(status_val) = state
                                        .client
                                        .call(json!({ "op": "account.status" }), PEN_STATUS_TIMEOUT)
                                        .await
                                {
                                    let recovered = build_status_payload(
                                        &state,
                                        Some(&status_val),
                                        Some(&login_url),
                                    );
                                    let recovered_id =
                                        recovered.account.as_ref().map(|a| a.account_id.as_str());
                                    let same_as_prior = prior_account_id.is_some()
                                        && recovered_id == prior_account_id.as_deref();
                                    if recovered.authenticated && !same_as_prior {
                                        if let Ok(mut cache) = state.redeemed_cache.lock() {
                                            *cache = None;
                                        }
                                        if let Ok(mut last) = state.last_seen_account_id.lock() {
                                            *last = recovered
                                                .account
                                                .as_ref()
                                                .map(|a| a.account_id.clone());
                                        }
                                        if let Ok(mut priors) = state.login_prior_accounts.lock() {
                                            priors.remove(device_code);
                                        }
                                        let mut ok_resp = json_response(StatusCode::OK, recovered);
                                        attach_origin_cors(
                                            &state.http_guard,
                                            &headers,
                                            &mut ok_resp,
                                        );
                                        return ok_resp;
                                    }
                                }
                                pen_error_response(err)
                            }
                            Ok(val) => {
                                if let Ok(mut cache) = state.redeemed_cache.lock() {
                                    *cache = None;
                                }
                                let payload =
                                    build_status_payload(&state, Some(&val), Some(&login_url));
                                if let Ok(mut last) = state.last_seen_account_id.lock() {
                                    *last = payload
                                        .authenticated
                                        .then(|| {
                                            payload.account.as_ref().map(|a| a.account_id.clone())
                                        })
                                        .flatten();
                                }
                                if let Ok(mut priors) = state.login_prior_accounts.lock() {
                                    priors.remove(device_code);
                                }
                                json_response(StatusCode::OK, payload)
                            }
                        }
                    }
                },
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

pub(super) async fn post_redeem(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
            Err(r) => *r,
            Ok(bytes) => match serde_json::from_slice::<RedeemRequestBody>(&bytes) {
                Err(_) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
                ),
                Ok(req) => match normalize_early_access_code(&req.code) {
                    None => json_response(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "error": "invalid_early_access_code",
                            "message": "Invalid invite code. Expected GOAT-XXXX-XXXX."
                        }),
                    ),
                    Some(code) => {
                        if let Some(mut r) = manage::reject_if_deleting(&state).await {
                            attach_origin_cors(&state.http_guard, &headers, &mut r);
                            return r;
                        }
                        let mut pen_req = json!({
                            "op": "account.early_access.redeem",
                            "code": code,
                        });
                        if let Some(raw) = req.login_url.as_deref().filter(|s| !s.trim().is_empty())
                        {
                            match validate_login_url(raw) {
                                Ok(u) => {
                                    pen_req["loginUrl"] = Value::String(u);
                                }
                                Err(msg) => {
                                    let mut r = json_response(
                                        StatusCode::BAD_REQUEST,
                                        json!({ "error": "invalid_login_url", "message": msg }),
                                    );
                                    attach_origin_cors(&state.http_guard, &headers, &mut r);
                                    return r;
                                }
                            }
                        }
                        match state.client.call(pen_req, PEN_MUTATION_TIMEOUT).await {
                            Err(err) => pen_error_response(err),
                            Ok(val) => {
                                let ea = extract_early_access(&val).unwrap_or_default();
                                let acct_id = clean_str(val.get("accountId"), 128)
                                    .or_else(|| {
                                        state
                                            .last_seen_account_id
                                            .lock()
                                            .ok()
                                            .and_then(|g| g.clone())
                                    })
                                    .unwrap_or_default();
                                if !acct_id.is_empty()
                                    && let Ok(mut cache) = state.redeemed_cache.lock()
                                {
                                    *cache = Some((acct_id, ea.clone(), std::time::Instant::now()));
                                }
                                let message = if ea.relay_allowed {
                                    format!("Early access unlocked ({} tier).", ea.tier)
                                } else {
                                    format!("Early access status updated ({}).", ea.status)
                                };
                                json_response(
                                    StatusCode::OK,
                                    AccountRedeemPayload {
                                        early_access: ea,
                                        message,
                                    },
                                )
                            }
                        }
                    }
                },
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

pub(super) async fn post_logout(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        manage::handle_logout_core(&state, &headers, body).await
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

/// 429 for a sign-in start over [LOGIN_START_LIMIT]: the same "rate_limited" code a login service 429 gets, a message
/// a person can act on and Retry-After in whole seconds (rounded up, at least 1).
pub(super) fn login_start_throttled(retry_after: Duration) -> Response {
    let secs = (retry_after.as_secs() + u64::from(retry_after.subsec_nanos() > 0)).max(1);
    let mut resp = json_response(
        StatusCode::TOO_MANY_REQUESTS,
        json!({
            "error": "rate_limited",
            "message": format!("Too many sign-in attempts. Try again in {secs} seconds."),
            "retryAfterSec": secs,
        }),
    );
    resp.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(secs));
    resp
}
