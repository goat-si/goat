//! Direct 1-click Google OAuth handoff and reverse-paste fallback (`#445` / ONB-3).
//!
//! Coordinates three pieces without exposing raw JWTs, `deviceCode`, or `handoffCode`:
//! 1. `validate_local_callback_origin` + `build_direct_oauth_url` for `POST /api/account/login`
//!    (and `/api/account/login/start`).
//! 2. `GET /api/account/oauth/callback?state=<nonce>&handoff=<handoffCode>` — public loopback
//!    top-level navigation guarded by single-use CSPRNG `state` nonce, redeeming the handoff at
//!    `POST {loginUrl}/v1/device/complete-handoff` and rendering a Recessed Precision HTML tab.
//! 3. `POST /api/account/login/handoff` — `ui_token`-authenticated reverse-paste fallback for
//!    SSH / headless / remote setups where the cloud callback displays the handoff code to paste.

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    AccountHttpState, AccountStatusPayload, MAX_BODY_BYTES, PEN_MUTATION_TIMEOUT,
    PEN_STATUS_TIMEOUT, attach_no_store_headers, attach_origin_cors, auth_ok, build_status_payload,
    json_response, read_bounded_body, sanitize_pen_error, validate_login_url,
};

const MAX_PENDING_HANDOFFS: usize = 16;
const AUTH_HANDOFF_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_AUTH_ERROR_BYTES: usize = 4096;

#[derive(Debug, Clone)]
pub(super) struct PendingHandoff {
    pub(super) nonce: String,
    pub(super) desktop: Option<&'static str>,
    pub(super) device_code: String,
    pub(super) provider: String,
    pub(super) login_url: String,
    pub(super) expires_at_ms: i64,
}

#[derive(Clone, Default)]
pub(super) struct PendingHandoffStore {
    entries: Arc<Mutex<Vec<PendingHandoff>>>,
    /// Bumped by clear() (sign-out), so a callback that took its entry before a sign-out cannot put it back.
    cleared: Arc<AtomicU64>,
}

impl PendingHandoffStore {
    pub(super) fn insert(&self, entry: PendingHandoff, now_ms: i64) {
        let Ok(mut guard) = self.entries.lock() else {
            return;
        };
        guard.retain(|e| e.expires_at_ms > now_ms && e.device_code != entry.device_code);
        while guard.len() >= MAX_PENDING_HANDOFFS {
            guard.remove(0);
        }
        guard.push(entry);
    }

    pub(super) fn take_by_nonce(&self, state: &str, now_ms: i64) -> Option<PendingHandoff> {
        let Ok(mut guard) = self.entries.lock() else {
            return None;
        };
        guard.retain(|e| e.expires_at_ms > now_ms);
        let mut matched_idx = None;
        for (idx, entry) in guard.iter().enumerate() {
            if crate::util::token_eq(&entry.nonce, state) {
                matched_idx = Some(idx);
            }
        }
        matched_idx.map(|idx| guard.remove(idx))
    }

    /// The sign-out generation; pass it back to restore().
    pub(super) fn generation(&self) -> u64 {
        self.cleared.load(Ordering::SeqCst)
    }

    /// Puts back an entry take_by_nonce returned when its redemption did not reach the auth service, unless it
    /// expired or a sign-out cleared the store since `generation` was read.
    pub(super) fn restore(&self, entry: PendingHandoff, generation: u64, now_ms: i64) {
        let Ok(mut guard) = self.entries.lock() else {
            return;
        };
        if self.cleared.load(Ordering::SeqCst) != generation || entry.expires_at_ms <= now_ms {
            return;
        }
        guard.retain(|e| e.expires_at_ms > now_ms && e.device_code != entry.device_code);
        while guard.len() >= MAX_PENDING_HANDOFFS {
            guard.remove(0);
        }
        guard.push(entry);
    }

    pub(super) fn find_for_manual_handoff(
        &self,
        device_code: Option<&str>,
        now_ms: i64,
    ) -> Option<PendingHandoff> {
        let Ok(mut guard) = self.entries.lock() else {
            return None;
        };
        guard.retain(|e| e.expires_at_ms > now_ms);
        if let Some(dc) = device_code {
            let mut matched = None;
            for entry in guard.iter() {
                if crate::util::token_eq(&entry.device_code, dc) {
                    matched = Some(entry.clone());
                }
            }
            matched
        } else {
            guard.last().cloned()
        }
    }

    pub(super) fn remove_by_device_code(&self, device_code: &str) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.retain(|e| !crate::util::token_eq(&e.device_code, device_code));
        }
    }

    pub(super) fn clear(&self) {
        if let Ok(mut guard) = self.entries.lock() {
            self.cleared.fetch_add(1, Ordering::SeqCst);
            guard.clear();
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginHandoffRequestBody {
    #[serde(default)]
    device_code: Option<String>,
    #[serde(alias = "code")]
    handoff_code: String,
    #[serde(default)]
    login_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountHandoffCompletePayload {
    pub ok: bool,
    #[serde(flatten)]
    pub status: AccountStatusPayload,
}

#[derive(Debug)]
enum HandoffRedeemError {
    Rejected(String),
    RateLimited(String),
    Upstream(String),
}

/// Generate a 244-bit CSPRNG URL-safe hex nonce (`>= 128` bits).
pub(super) fn generate_handoff_nonce() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(super) fn build_auth_http_client() -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(AUTH_HANDOFF_TIMEOUT);
    for env_key in ["SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS"] {
        let Ok(path) = std::env::var(env_key) else {
            continue;
        };
        let trimmed = path.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(pem) = std::fs::read(trimmed) else {
            continue;
        };
        if let Ok(certs) = reqwest::Certificate::from_pem_bundle(&pem) {
            for cert in certs {
                builder = builder.add_root_certificate(cert);
            }
        }
    }
    builder.build().unwrap_or_else(|_| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(AUTH_HANDOFF_TIMEOUT)
            .build()
            .expect("default auth http client")
    })
}

/// Strictly validate `localCallbackOrigin`: ONLY `http://127.0.0.1:<port>` or
/// `http://localhost:<port>` (`1..=65535`), empty/`/` path, no credentials, query, or fragment.
pub(super) fn validate_local_callback_origin(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err(
            "localCallbackOrigin must be http://127.0.0.1:<port> or http://localhost:<port>",
        );
    }
    if trimmed.contains('?') || trimmed.contains('#') || trimmed.contains('@') {
        return Err("localCallbackOrigin must not contain credentials, query, or fragment");
    }
    let parsed = url::Url::parse(trimmed).map_err(
        |_| "localCallbackOrigin must be http://127.0.0.1:<port> or http://localhost:<port>",
    )?;
    if parsed.scheme() != "http" {
        return Err("localCallbackOrigin must use http:// on loopback");
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("localCallbackOrigin must not contain credentials, query, or fragment");
    }
    if !matches!(parsed.path(), "" | "/") {
        return Err("localCallbackOrigin must not include a path");
    }
    let canonical_host = match parsed.host() {
        Some(url::Host::Ipv4(v4)) if v4 == Ipv4Addr::LOCALHOST => "127.0.0.1",
        Some(url::Host::Domain(d)) if d.eq_ignore_ascii_case("localhost") => "localhost",
        _ => return Err("localCallbackOrigin host must be 127.0.0.1 or localhost"),
    };
    let Some(port) = parsed.port() else {
        return Err("localCallbackOrigin must include an explicit loopback port");
    };
    if port == 0 {
        return Err("localCallbackOrigin port must be 1..=65535");
    }
    Ok(format!("http://{canonical_host}:{port}"))
}

pub(super) fn build_direct_oauth_url(
    login_url: &str,
    provider: &str,
    user_code: &str,
    local_callback_origin: &str,
    state: &str,
) -> Option<String> {
    if !matches!(provider, "google" | "github") {
        return None;
    }
    let base = format!(
        "{}/v1/oauth/{provider}/start",
        login_url.trim_end_matches('/')
    );
    let mut parsed = url::Url::parse(&base).ok()?;
    let callback_url = format!("{local_callback_origin}/api/account/oauth/callback");
    {
        let mut pairs = parsed.query_pairs_mut();
        pairs
            .append_pair("code", user_code)
            .append_pair("callback", &callback_url)
            .append_pair("state", state);
        if provider == "google" {
            pairs.append_pair("prompt", "select_account");
        }
    }
    Some(parsed.into())
}

fn is_valid_token_param(value: &str, min_len: usize, max_len: usize) -> bool {
    value.len() >= min_len
        && value.len() <= max_len
        && value.is_ascii()
        && !value
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
}

fn sanitize_auth_error(raw: &str, device_code: &str, handoff_code: &str) -> String {
    let cleaned = sanitize_pen_error(raw);
    if (!device_code.is_empty() && cleaned.contains(device_code))
        || (!handoff_code.is_empty() && cleaned.contains(handoff_code))
    {
        return "Sign-in handoff was rejected by the auth service.".to_owned();
    }
    cleaned
}

async fn redeem_handoff_at_auth(
    http_client: &reqwest::Client,
    login_url: &str,
    device_code: &str,
    handoff_code: &str,
) -> Result<(), HandoffRedeemError> {
    let endpoint = format!(
        "{}/v1/device/complete-handoff",
        login_url.trim_end_matches('/')
    );
    let resp = http_client
        .post(&endpoint)
        .header(header::ACCEPT, "application/json")
        .json(&json!({
            "deviceCode": device_code,
            "handoffCode": handoff_code,
        }))
        .send()
        .await
        .map_err(|_| {
            HandoffRedeemError::Upstream("Could not reach the GOAT auth service.".to_owned())
        })?;

    let status = resp.status();
    if status.is_success() {
        if status == reqwest::StatusCode::NO_CONTENT {
            return Ok(());
        }
        let content_type = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if content_type.contains("text/html") || content_type.contains("application/xhtml+xml") {
            return Err(HandoffRedeemError::Upstream(
                "Received an HTML page instead of the GOAT auth service (check Wi-Fi captive portal or proxy).".to_owned(),
            ));
        }
        let body_bytes = resp
            .bytes()
            .await
            .map(|b| b.slice(..b.len().min(MAX_AUTH_ERROR_BYTES)))
            .unwrap_or_default();
        let valid_json_obj = !body_bytes.is_empty()
            && serde_json::from_slice::<Value>(&body_bytes)
                .ok()
                .is_some_and(|v| v.is_object());
        if valid_json_obj {
            return Ok(());
        }
        return Err(HandoffRedeemError::Upstream(
            "Received an unexpected non-JSON response from the GOAT auth service (check network proxy or captive portal).".to_owned(),
        ));
    }

    let body_bytes = resp
        .bytes()
        .await
        .map(|b| b.slice(..b.len().min(MAX_AUTH_ERROR_BYTES)))
        .unwrap_or_default();
    let parsed_msg = serde_json::from_slice::<Value>(&body_bytes)
        .ok()
        .and_then(|v| {
            v.get("message")
                .or_else(|| v.get("error_description"))
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| format!("Auth service returned HTTP {}.", status.as_u16()));
    let safe_msg = sanitize_auth_error(&parsed_msg, device_code, handoff_code);

    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        Err(HandoffRedeemError::RateLimited(safe_msg))
    } else if matches!(
        status,
        reqwest::StatusCode::BAD_REQUEST
            | reqwest::StatusCode::UNAUTHORIZED
            | reqwest::StatusCode::FORBIDDEN
            | reqwest::StatusCode::NOT_FOUND
            | reqwest::StatusCode::CONFLICT
            | reqwest::StatusCode::GONE
    ) {
        Err(HandoffRedeemError::Rejected(safe_msg))
    } else {
        Err(HandoffRedeemError::Upstream(safe_msg))
    }
}

// Bind the return target to the authenticated start, never to data supplied by the redirect.
pub(super) fn desktop_origin(headers: &HeaderMap) -> Option<&'static str> {
    match headers.get(header::ORIGIN)?.to_str().ok()? {
        "goat2://app" => Some("goat2"),
        "goat2-nightly://app" => Some("goat2-nightly"),
        "goat2-dev://app" => Some("goat2-dev"),
        "goat2-preview://app" => Some("goat2-preview"),
        _ => None,
    }
}

fn confirmed_login(status: &AccountStatusPayload) -> bool {
    !status.deletion_pending
        && match status.mesh_join.as_ref().map(|join| join.state.as_str()) {
            Some("joining" | "pending_approval" | "waiting_for_online_member") => true,
            None | Some("joined") => {
                status.authenticated
                    && status
                        .account
                        .as_ref()
                        .is_some_and(|account| !account.account_id.is_empty())
            }
            Some(_) => false,
        }
}

// A disconnected browser must not cancel an already redeemed flight. Join the bounded Pen
// call before answering. A timeout means unconfirmed, never fall back to a previous account.
async fn complete_handoff(
    state: AccountHttpState,
    generation: u64,
    provider: String,
    device_code: String,
    login_url: String,
) -> Result<AccountStatusPayload, StatusCode> {
    tokio::spawn(async move {
        let _account = state.mutation_lock.lock().await;
        if state.pending_handoffs.generation() != generation {
            return Err(StatusCode::CONFLICT);
        }
        let pen_req = json!({
            "op": "account.login.complete",
            "provider": provider,
            "deviceCode": device_code,
            "loginUrl": login_url,
            "expiresIn": 120,
            "interval": 1,
            "hasHostPhones": super::pending_http::host_has_paired_phones_flag(state.data_dir.as_deref()),
        });
        let result = state.client.call(pen_req, PEN_MUTATION_TIMEOUT).await;
        state.shared_caches.changed();
        let raw = result.map_err(|err| {
            tracing::warn!(reason = pen_error_kind(&err), "Pen could not confirm sign-in");
            StatusCode::BAD_GATEWAY
        })?;
        let status = build_status_payload(&state, Some(&raw), Some(&login_url));
        if !confirmed_login(&status) {
            return Err(StatusCode::CONFLICT);
        }
        Ok(status)
    }).await.unwrap_or(Err(StatusCode::INTERNAL_SERVER_ERROR))
}

fn pen_error_kind(err: &super::PenAccountError) -> &'static str {
    match err {
        super::PenAccountError::Unavailable(_) => "pen_unavailable",
        super::PenAccountError::Refused(_) | super::PenAccountError::Coded { .. } => "pen_refused",
        super::PenAccountError::Protocol(_) => "pen_protocol",
    }
}

fn html_callback_response(
    status: StatusCode,
    title_ko: &str,
    subtitle_en: &str,
    detail_ko: &str,
    detail_en: &str,
    ok: bool,
    desktop: Option<&str>,
) -> Response {
    let csp_nonce = Uuid::new_v4().simple().to_string();
    let icon_svg = if ok {
        r#"<svg width="20" height="20" viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M4.5 10.5L8.25 14.25L15.5 6.5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
    } else {
        r#"<svg width="20" height="20" viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M6 6L14 14M14 6L6 14" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/></svg>"#
    };
    let badge_class = if ok {
        "badge badge-ok"
    } else {
        "badge badge-err"
    };
    let return_link = match desktop {
        Some(scheme) if ok => format!(
            r#"<a id="open" href="{scheme}://open">GOAT 2 앱 열기 <span lang="en">Open GOAT 2</span></a>
<script nonce="{csp_nonce}">location.assign(document.getElementById("open").href);</script>"#
        ),
        _ => String::new(),
    };

    let body = format!(
        r#"<!doctype html>
<html lang="ko">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="dark light">
<title>{subtitle_en}</title>
<style nonce="{csp_nonce}">
:root{{--bg:#FFFFFF;--card:#F7F8FA;--border:#E2E4E9;--fg:#111215;--muted:#5A5D66;--ok-bg:#ECFDF3;--ok-fg:#0E7A45;--err-bg:#FEF2F2;--err-fg:#B42318;}}
@media (prefers-color-scheme: dark){{:root{{--bg:#020203;--card:#0E0E10;--border:#1E1F24;--fg:#F1F2F4;--muted:#8C8F98;--ok-bg:#0A1F14;--ok-fg:#3DDC84;--err-bg:#210D0E;--err-fg:#F87171;}}}}
*{{box-sizing:border-box;margin:0;padding:0;}}
html,body{{height:100%;background:var(--bg);color:var(--fg);font-family:-apple-system,BlinkMacSystemFont,"SF Pro Text","Inter",system-ui,sans-serif;-webkit-font-smoothing:antialiased;}}
body{{display:flex;align-items:center;justify-content:center;padding:24px;}}
main{{width:100%;max-width:420px;background:var(--card);border:1px solid var(--border);border-radius:14px;padding:28px 26px;}}
.brand{{font-size:11px;font-weight:600;letter-spacing:0.12em;text-transform:uppercase;color:var(--muted);margin-bottom:18px;}}
.row{{display:flex;align-items:center;gap:12px;margin-bottom:12px;}}
.badge{{width:34px;height:34px;border-radius:9px;display:flex;align-items:center;justify-content:center;flex-shrink:0;}}
.badge-ok{{background:var(--ok-bg);color:var(--ok-fg);}}
.badge-err{{background:var(--err-bg);color:var(--err-fg);}}
h1{{font-size:16px;font-weight:600;line-height:1.35;letter-spacing:-0.01em;}}
.sub{{font-size:13px;color:var(--muted);margin-top:2px;}}
p{{font-size:13px;line-height:1.55;color:var(--muted);margin-top:14px;}}
#open{{display:flex;justify-content:center;align-items:center;gap:.6rem;flex-wrap:wrap;margin-top:1.4rem;padding:.8rem;border-radius:.6rem;background:var(--fg);color:var(--bg);font-size:.9rem;font-weight:600;text-decoration:none;}}
#open span{{font-size:.8rem;font-weight:400;}}
#open:focus-visible{{outline:medium solid var(--fg);outline-offset:.2rem;}}
.en{{margin-top:4px;font-size:12px;opacity:0.85;}}
</style>
</head>
<body>
<main>
<div class="brand">GOAT 2</div>
<div class="row">
<div class="{badge_class}">{icon_svg}</div>
<div>
<h1>{title_ko}</h1>
<div class="sub">{subtitle_en}</div>
</div>
</div>
<p>{detail_ko}</p>
<p class="en">{detail_en}</p>
{return_link}
</main>
</body>
</html>"#
    );

    let mut resp = (status, body).into_response();
    attach_no_store_headers(&mut resp);
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    let csp = format!(
        "default-src 'none'; style-src 'nonce-{csp_nonce}'; script-src 'nonce-{csp_nonce}'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
    );
    if let Ok(val) = HeaderValue::from_str(&csp) {
        h.insert(header::CONTENT_SECURITY_POLICY, val);
    }
    resp
}

/// Public loopback callback: `GET /api/account/oauth/callback?state=<nonce>&handoff=<handoffCode>`.
/// Protected by single-use CSPRNG `state` nonce (never requires Bearer `ui_token`).
pub(super) async fn get_oauth_callback(
    State(state): State<AccountHttpState>,
    uri: Uri,
) -> Response {
    let mut state_param: Option<String> = None;
    let mut handoff_param: Option<String> = None;
    let mut error_param: Option<String> = None;
    for (k, v) in url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()) {
        match k.as_ref() {
            "state" if state_param.is_none() => state_param = Some(v.into_owned()),
            "handoff" if handoff_param.is_none() => handoff_param = Some(v.into_owned()),
            "error" if error_param.is_none() => error_param = Some(v.into_owned()),
            _ => {}
        }
    }

    if error_param.is_some() {
        tracing::warn!("oauth callback: the auth service reported an error or cancellation");
        return html_callback_response(
            StatusCode::BAD_REQUEST,
            "로그인 취소됨 · GOAT 2 앱에서 다시 시도하세요",
            "Sign-in canceled · Return to GOAT 2",
            "인증이 취소되었거나 완료되지 않았습니다. 이 창을 닫고 GOAT 2 앱에서 다시 시도하세요.",
            "Authentication was canceled or could not finish. Close this tab and try again in GOAT 2.",
            false,
            None,
        );
    }

    let Some(state_val) = state_param.filter(|s| is_valid_token_param(s, 16, 256)) else {
        tracing::warn!("oauth callback: missing or malformed state");
        return html_callback_response(
            StatusCode::BAD_REQUEST,
            "유효하지 않은 로그인 요청입니다",
            "Invalid sign-in callback · Return to GOAT 2",
            "로그인 상태 값이 없거나 만료되었습니다. GOAT 2 앱에서 다시 로그인을 시작하세요.",
            "The sign-in state parameter is missing or malformed. Start sign-in again from GOAT 2.",
            false,
            None,
        );
    };

    let Some(handoff_val) = handoff_param.filter(|h| is_valid_token_param(h, 4, 256)) else {
        tracing::warn!("oauth callback: missing or malformed handoff code");
        return html_callback_response(
            StatusCode::BAD_REQUEST,
            "유효하지 않은 로그인 코드입니다",
            "Invalid handoff code · Return to GOAT 2",
            "인증 핸드오프 코드가 없거나 잘못되었습니다. GOAT 2 앱에서 다시 시도하세요.",
            "The handoff code is missing or malformed. Return to GOAT 2 and try again.",
            false,
            None,
        );
    };

    // Nothing is redeemed while the account is being deleted, and nothing either when this
    // machine cannot tell (the state stays, so reloading the tab retries).
    match state
        .client
        .call(json!({ "op": "account.status" }), PEN_STATUS_TIMEOUT)
        .await
    {
        Ok(status) if super::manage::raw_is_deleting(&status) => {
            tracing::warn!("oauth callback: refused while the account is being deleted");
            return html_callback_response(
                StatusCode::CONFLICT,
                "계정 삭제가 진행 중입니다",
                "Account deletion in progress · Return to GOAT 2",
                "계정 삭제가 끝난 뒤 GOAT 2 앱에서 다시 로그인하세요.",
                "This account is being deleted. Sign in again from GOAT 2 once the deletion has finished.",
                false,
                None,
            );
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(
                reason = pen_error_kind(&err),
                "oauth callback: could not read the account state"
            );
            return html_callback_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "GOAT 2가 계정 상태를 확인하지 못했습니다",
                "Account state unavailable · Return to GOAT 2",
                "잠시 후 이 페이지를 새로 고쳐 다시 시도하세요.",
                "GOAT 2 could not check this machine's account state. Reload this page in a moment to try again.",
                false,
                None,
            );
        }
    }

    let generation = state.pending_handoffs.generation();
    let Some(pending) = state
        .pending_handoffs
        .take_by_nonce(&state_val, now_unix_ms())
    else {
        tracing::warn!("oauth callback: state unknown, already used or expired");
        return html_callback_response(
            StatusCode::BAD_REQUEST,
            "로그인 세션이 만료되었거나 이미 사용되었습니다",
            "Sign-in session expired · Return to GOAT 2",
            "이 콜백 링크는 이미 사용되었거나 만료되었습니다. GOAT 2 앱에서 새 로그인을 시작하세요.",
            "This sign-in link has already been used or expired. Start a fresh sign-in in GOAT 2.",
            false,
            None,
        );
    };

    match redeem_handoff_at_auth(
        &state.http_client,
        &pending.login_url,
        &pending.device_code,
        &handoff_val,
    )
    .await
    {
        // A sign-out while the handoff was being redeemed ended this sign-in: Pen is not asked to
        // finish it, or the machine would be signed back in.
        Ok(()) if state.pending_handoffs.generation() != generation => {
            tracing::warn!("oauth callback: signed out while the handoff was redeemed");
            html_callback_response(
                StatusCode::CONFLICT,
                "로그인이 취소되었습니다",
                "Sign-in canceled · Return to GOAT 2",
                "이 로그인 도중 로그아웃되었습니다. GOAT 2 앱에서 새 로그인을 시작하세요.",
                "You signed out while this sign-in was finishing. Start a fresh sign-in in GOAT 2.",
                false,
                None,
            )
        }
        Ok(()) => {
            let status = complete_handoff(
                state,
                generation,
                pending.provider,
                pending.device_code,
                pending.login_url,
            )
            .await;
            match status {
                Err(code) => html_callback_response(
                    code,
                    "앱에서 로그인을 확인하지 못했어요",
                    "Sign-in not confirmed",
                    "GOAT 2에서 연결 상태를 확인하고 필요하면 다시 로그인하세요.",
                    "Check the connection in GOAT 2 and sign in again if needed.",
                    false,
                    None,
                ),
                Ok(status)
                    if status
                        .mesh_join
                        .as_ref()
                        .is_some_and(|join| join.state != "joined") =>
                {
                    html_callback_response(
                        StatusCode::OK,
                        "브라우저 로그인이 완료됐어요",
                        "Browser sign-in complete",
                        "GOAT 2 앱에서 기기 연결을 계속하거나 이 컴퓨터에서 먼저 시작하세요.",
                        "Return to GOAT 2 to finish linking devices or start on this computer.",
                        true,
                        pending.desktop,
                    )
                }
                Ok(_) => html_callback_response(
                    StatusCode::OK,
                    "로그인 완료 · GOAT 2 앱으로 돌아가세요",
                    "Signed in · Return to GOAT 2",
                    "앱이 열리지 않으면 직접 열어 주세요. 이 탭은 닫아도 됩니다.",
                    "If GOAT 2 does not open, open it manually. You can close this tab.",
                    true,
                    pending.desktop,
                ),
            }
        }
        Err(HandoffRedeemError::Rejected(_)) => {
            tracing::warn!("oauth callback: the auth service rejected the handoff");
            html_callback_response(
                StatusCode::BAD_REQUEST,
                "로그인 확인에 실패했습니다",
                "Sign-in verification failed · Return to GOAT 2",
                "인증 코드가 만료되었거나 거부되었습니다. GOAT 2 앱에서 다시 로그인을 시도하세요.",
                "The handoff code was rejected or expired. Return to GOAT 2 to start again.",
                false,
                None,
            )
        }
        // The auth service did not confirm the redemption (busy, unreachable, or it answered 5xx or lost the answer):
        // keep the state so reloading this tab retries. The service claims the handoff atomically, so a retry after a
        // redemption that did land gets 409 (a rejection page) while Pen's poll still picks up the approved device code.
        Err(HandoffRedeemError::RateLimited(_) | HandoffRedeemError::Upstream(_)) => {
            tracing::warn!(
                "oauth callback: the auth service was busy or unreachable; reloading retries"
            );
            state
                .pending_handoffs
                .restore(pending, generation, now_unix_ms());
            html_callback_response(
                StatusCode::BAD_GATEWAY,
                "인증 서버에 연결하지 못했습니다",
                "Auth service unreachable · Return to GOAT 2",
                "잠시 후 이 페이지를 새로 고쳐 다시 시도하세요.",
                "Could not reach the GOAT auth service. Reload this page in a moment to try again.",
                false,
                None,
            )
        }
    }
}

/// Authenticated reverse-paste fallback: `POST /api/account/login/handoff`.
pub(super) async fn post_login_handoff(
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
            Ok(bytes) => match serde_json::from_slice::<LoginHandoffRequestBody>(&bytes) {
                Err(_) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
                ),
                Ok(req) => handle_manual_handoff(&state, req).await,
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

async fn handle_manual_handoff(state: &AccountHttpState, req: LoginHandoffRequestBody) -> Response {
    let generation = state.pending_handoffs.generation();
    if let Some(resp) = super::manage::reject_if_deleting(state).await {
        return resp;
    }
    let handoff_code = req.handoff_code.trim();
    if !is_valid_token_param(handoff_code, 4, 256) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "invalid_handoff_code",
                "message": "handoffCode must be a valid non-empty code"
            }),
        );
    }

    let explicit_device_code = match req.device_code.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            if trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "error": "invalid_device_code",
                        "message": "deviceCode is malformed"
                    }),
                );
            }
            Some(trimmed.to_owned())
        }
        _ => None,
    };

    let override_login_url = match req.login_url.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match validate_login_url(raw) {
            Ok(u) => Some(u),
            Err(msg) => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid_login_url", "message": msg }),
                );
            }
        },
        _ => None,
    };

    let now_ms = now_unix_ms();
    let (device_code, provider, login_url) = match state
        .pending_handoffs
        .find_for_manual_handoff(explicit_device_code.as_deref(), now_ms)
    {
        Some(pending) => (
            pending.device_code,
            pending.provider,
            override_login_url.unwrap_or(pending.login_url),
        ),
        None => match explicit_device_code {
            Some(dc) => (
                dc,
                "google".to_owned(),
                override_login_url.unwrap_or_else(|| state.env.resolved_default_login_url()),
            ),
            None => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "error": "no_pending_login",
                        "message": "No active sign-in session found. Start sign-in first."
                    }),
                );
            }
        },
    };

    match redeem_handoff_at_auth(&state.http_client, &login_url, &device_code, handoff_code).await {
        Err(HandoffRedeemError::Rejected(msg)) => json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "handoff_rejected", "message": msg }),
        ),
        Err(HandoffRedeemError::RateLimited(msg)) => json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "error": "rate_limited", "message": msg }),
        ),
        Err(HandoffRedeemError::Upstream(msg)) => json_response(
            StatusCode::BAD_GATEWAY,
            json!({ "error": "auth_upstream_error", "message": msg }),
        ),
        Ok(()) => {
            state.pending_handoffs.remove_by_device_code(&device_code);
            let status_payload = match complete_handoff(
                state.clone(),
                generation,
                provider,
                device_code,
                login_url,
            )
            .await
            {
                Ok(status) => status,
                Err(code) => {
                    return json_response(
                        code,
                        json!({
                            "error": "sign_in_unconfirmed", "message": "Sign-in not confirmed. Check the connection and try again."
                        }),
                    );
                }
            };
            json_response(
                StatusCode::OK,
                AccountHandoffCompletePayload {
                    ok: true,
                    status: status_payload,
                },
            )
        }
    }
}

#[cfg(test)]
#[path = "account_oauth_handoff_tests.rs"]
mod tests;
