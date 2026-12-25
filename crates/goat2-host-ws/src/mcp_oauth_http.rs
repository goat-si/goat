//! Local-UI routes for the centralized MCP OAuth gateway (W4-5):
//!
//! - `GET /api/mcp/oauth/status`, `POST /api/mcp/oauth/login`, `POST /api/mcp/oauth/revoke`:
//!   ui-token Bearer, checked in constant time before the body is read.
//! - `GET /api/mcp/oauth/callback`: the authorization server's redirect, a top-level navigation
//!   (`http_guard` lets it through only as `Sec-Fetch-Mode: navigate` + `Sec-Fetch-Dest: document`).
//!   It needs no ui token; a single-use 256-bit state created by `/login` and PKCE protect it.
//!   The page it renders carries no token, sends no referrer and runs no script.
//!
//! The broker behind [McpOAuthApi] lives in goat2-host-mcp; the facade wires it in. Sign-in is
//! always started on the machine whose browser signs in. This host's own servers return to this
//! host's loopback port. A server configured on another machine is signed in from here too: the
//! `remote` routes relay the sign-in over Pen 2 and it returns to a loopback listener opened for
//! that sign-in alone, which hands the answer to that machine; that machine keeps the tokens
//! ([crate::mcp_oauth_relay], [crate::mcp_oauth_loopback]).

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use goat2_contracts::{
    MCP_OAUTH_CALLBACK_PATH, MCP_OAUTH_LOGIN_PATH, MCP_OAUTH_REVOKE_PATH, MCP_OAUTH_STATUS_PATH,
    McpOAuthErrorBody, McpOAuthErrorCode, McpOAuthLoginRequest, McpOAuthRevokeRequest,
};
use goat2_host_ports::mcp_oauth::{McpOAuthApi, McpOAuthCallback};
use serde_json::json;

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::connectors_http::transfer::login_failure;
use crate::http_guard::HttpGuard;
use crate::mcp_oauth_loopback::LoopbackListeners;
use crate::mcp_oauth_relay::McpOAuthRelay;

pub(crate) const MAX_BODY_BYTES: usize = 16 * 1024;

#[derive(Clone)]
pub(crate) struct McpOAuthHttpState {
    pub(crate) api: Arc<dyn McpOAuthApi>,
    pub(crate) ui_token: String,
    pub(crate) http_guard: HttpGuard,
    /// How another machine's sign-ins are relayed (None: this host signs in only its own servers).
    pub(crate) relay: Option<Arc<dyn McpOAuthRelay>>,
    /// The loopback listeners of the sign-ins relayed for other machines.
    pub(crate) listeners: Arc<LoopbackListeners>,
}

/// The `/api/mcp/oauth/*` router; with a `relay`, also the `/api/mcp/oauth/remote/*` routes.
pub fn router(
    api: Arc<dyn McpOAuthApi>,
    ui_token: String,
    http_guard: HttpGuard,
    relay: Option<Arc<dyn McpOAuthRelay>>,
) -> Router {
    let state = McpOAuthHttpState {
        api,
        ui_token,
        http_guard,
        relay,
        listeners: Arc::default(),
    };
    let router = Router::new()
        .route(
            MCP_OAUTH_STATUS_PATH,
            get(get_status).options(preflight_get),
        )
        .route(
            MCP_OAUTH_LOGIN_PATH,
            post(post_login).options(preflight_post),
        )
        .route(
            MCP_OAUTH_REVOKE_PATH,
            post(post_revoke).options(preflight_post),
        )
        .route(MCP_OAUTH_CALLBACK_PATH, get(get_callback));
    crate::mcp_oauth_relay::remote_routes(router).with_state(state)
}

pub(crate) async fn preflight_get(
    State(s): State<McpOAuthHttpState>,
    headers: HeaderMap,
) -> Response {
    cors_preflight_response(
        &s.http_guard,
        &headers,
        "GET, OPTIONS",
        "Authorization, Content-Type",
    )
}

pub(crate) async fn preflight_post(
    State(s): State<McpOAuthHttpState>,
    headers: HeaderMap,
) -> Response {
    cors_preflight_response(
        &s.http_guard,
        &headers,
        "POST, OPTIONS",
        "Authorization, Content-Type",
    )
}

pub(crate) fn finish(s: &McpOAuthHttpState, headers: &HeaderMap, mut resp: Response) -> Response {
    attach_no_store_headers(&mut resp);
    attach_origin_cors(&s.http_guard, headers, &mut resp);
    resp
}

pub(crate) fn unauthorized(s: &McpOAuthHttpState, headers: &HeaderMap) -> Response {
    finish(
        s,
        headers,
        json_response(
            StatusCode::UNAUTHORIZED,
            json!({"code": "unauthorized", "message": "Missing or invalid host UI bearer token."}),
        ),
    )
}

pub(crate) fn status_for(code: McpOAuthErrorCode) -> StatusCode {
    match code {
        McpOAuthErrorCode::InvalidRequest | McpOAuthErrorCode::NotHttpServer => {
            StatusCode::BAD_REQUEST
        }
        McpOAuthErrorCode::Store => StatusCode::INTERNAL_SERVER_ERROR,
        McpOAuthErrorCode::TooManySignIns => StatusCode::TOO_MANY_REQUESTS,
        _ => StatusCode::BAD_GATEWAY,
    }
}

pub(crate) fn oauth_error(
    s: &McpOAuthHttpState,
    headers: &HeaderMap,
    code: McpOAuthErrorCode,
) -> Response {
    finish(
        s,
        headers,
        json_response(status_for(code), McpOAuthErrorBody::from(code)),
    )
}

/// [oauth_error] for a sign-in that did not start, with the reason a Google Workspace app may not be
/// connected.
pub(crate) fn login_error(
    s: &McpOAuthHttpState,
    headers: &HeaderMap,
    server: &str,
    code: McpOAuthErrorCode,
) -> Response {
    finish(
        s,
        headers,
        login_failure(&*s.api, server, code, status_for(code)),
    )
}

pub(crate) async fn read_json<T: serde::de::DeserializeOwned>(
    s: &McpOAuthHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Result<T, Response> {
    let bytes = read_bounded_body(headers, body, MAX_BODY_BYTES)
        .await
        .map_err(|resp| finish(s, headers, *resp))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| oauth_error(s, headers, McpOAuthErrorCode::InvalidRequest))
}

async fn get_status(State(s): State<McpOAuthHttpState>, headers: HeaderMap) -> Response {
    if !auth_ok(&headers, &s.ui_token) {
        return unauthorized(&s, &headers);
    }
    finish(&s, &headers, json_response(StatusCode::OK, s.api.status()))
}

/// The loopback redirect URI for this host (RFC 8252 section 7.3: IP literal, the bound port).
pub(crate) fn redirect_uri(s: &McpOAuthHttpState) -> Option<String> {
    let port = s.http_guard.config().bound_port?;
    Some(format!("http://127.0.0.1:{port}{MCP_OAUTH_CALLBACK_PATH}"))
}

async fn post_login(
    State(s): State<McpOAuthHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !auth_ok(&headers, &s.ui_token) {
        return unauthorized(&s, &headers);
    }
    let req: McpOAuthLoginRequest = match read_json(&s, &headers, body).await {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let Some(redirect) = redirect_uri(&s) else {
        return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidRequest);
    };
    let server = req.server.clone();
    match s.api.begin_login(req, &redirect).await {
        Ok(started) => finish(&s, &headers, json_response(StatusCode::OK, started)),
        Err(code) => login_error(&s, &headers, &server, code),
    }
}

async fn post_revoke(
    State(s): State<McpOAuthHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !auth_ok(&headers, &s.ui_token) {
        return unauthorized(&s, &headers);
    }
    let req: McpOAuthRevokeRequest = match read_json(&s, &headers, body).await {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    if !goat2_contracts::is_valid_mcp_server_name(&req.server) {
        return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidRequest);
    }
    match s
        .api
        .revoke_account(&req.server, req.account_id.as_deref())
        .await
    {
        Ok(()) => finish(&s, &headers, json_response(StatusCode::OK, s.api.status())),
        Err(code) => oauth_error(&s, &headers, code),
    }
}

fn escape_html(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '&' => "&amp;".to_owned(),
            '<' => "&lt;".to_owned(),
            '>' => "&gt;".to_owned(),
            '"' => "&quot;".to_owned(),
            '\'' => "&#39;".to_owned(),
            c => c.to_string(),
        })
        .collect()
}

/// The callback page's only style. The page runs no script; this block is allowed by its hash.
const CALLBACK_STYLE: &str = ":root{color-scheme:light dark;--bg:#F5F5F5;--card:#FFFFFF;--fg:#0B0B0C;--muted:#5F5F66;--line:#E4E4E7}@media (prefers-color-scheme:dark){:root{--bg:#070708;--card:#0B0B0C;--fg:#F4F4F5;--muted:#A1A1AA;--line:#27272A}}*{box-sizing:border-box}html,body{height:100%;margin:0}body{display:grid;place-items:center;padding:24px;background:var(--bg);color:var(--fg);font:15px/1.55 -apple-system,BlinkMacSystemFont,\"Segoe UI\",system-ui,\"Apple SD Gothic Neo\",\"Noto Sans KR\",\"Hiragino Sans\",\"Noto Sans SC\",sans-serif;word-break:keep-all;overflow-wrap:anywhere}main{width:100%;max-width:400px;padding:32px 28px;border:1px solid var(--line);border-radius:16px;background:var(--card);text-align:center}.brand{margin:0 0 20px;color:var(--muted);font-size:12px;font-weight:600;letter-spacing:.08em;text-transform:uppercase}svg{display:block;margin:0 auto 16px;width:40px;height:40px;color:var(--fg)}h1{margin:0 0 8px;font-size:20px;font-weight:600;letter-spacing:-.01em}p{margin:0}.detail{color:var(--fg)}.next{margin-top:16px;padding-top:16px;border-top:1px solid var(--line);color:var(--muted);font-size:13px}";

/// `'sha256-<base64>'` of [CALLBACK_STYLE] for the page's Content-Security-Policy.
fn callback_style_hash() -> &'static str {
    static HASH: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        use base64::Engine as _;
        use sha2::Digest as _;
        let digest = sha2::Sha256::digest(CALLBACK_STYLE.as_bytes());
        format!(
            "'sha256-{}'",
            base64::engine::general_purpose::STANDARD.encode(digest)
        )
    });
    &HASH
}

/// The page's words in one language: title and next step for success and failure, and the
/// "connected to" line (`{server}` is replaced by the escaped server name).
pub(crate) struct CallbackCopy {
    lang: &'static str,
    ok_title: &'static str,
    ok_detail: &'static str,
    ok_next: &'static str,
    fail_title: &'static str,
    fail_next: &'static str,
}

const CALLBACK_COPY: [CallbackCopy; 9] = [
    CallbackCopy {
        lang: "en",
        ok_title: "Signed in",
        ok_detail: "GOAT is connected to {server}.",
        ok_next: "You can close this tab and return to GOAT.",
        fail_title: "Sign-in didn\u{2019}t finish",
        fail_next: "Return to GOAT and choose Sign in to try again.",
    },
    CallbackCopy {
        lang: "ko",
        ok_title: "로그인했습니다",
        ok_detail: "GOAT가 {server}에 연결됐어요.",
        ok_next: "이 탭을 닫고 GOAT로 돌아가세요.",
        fail_title: "로그인을 완료하지 못했어요",
        fail_next: "GOAT로 돌아가 로그인을 다시 시도하세요.",
    },
    CallbackCopy {
        lang: "ja",
        ok_title: "サインインしました",
        ok_detail: "GOAT は {server} に接続されました。",
        ok_next: "このタブを閉じて GOAT に戻ってください。",
        fail_title: "サインインが完了しませんでした",
        fail_next: "GOAT に戻って、もう一度サインインしてください。",
    },
    CallbackCopy {
        lang: "zh",
        ok_title: "已登录",
        ok_detail: "GOAT 已连接到 {server}。",
        ok_next: "你可以关闭此标签页并返回 GOAT。",
        fail_title: "登录未完成",
        fail_next: "请返回 GOAT 并重新登录。",
    },
    CallbackCopy {
        lang: "de",
        ok_title: "Angemeldet",
        ok_detail: "GOAT ist mit {server} verbunden.",
        ok_next: "Du kannst diesen Tab schließen und zu GOAT zurückkehren.",
        fail_title: "Anmeldung nicht abgeschlossen",
        fail_next: "Kehre zu GOAT zurück und melde dich erneut an.",
    },
    CallbackCopy {
        lang: "es",
        ok_title: "Sesión iniciada",
        ok_detail: "GOAT está conectado a {server}.",
        ok_next: "Puedes cerrar esta pestaña y volver a GOAT.",
        fail_title: "No se completó el inicio de sesión",
        fail_next: "Vuelve a GOAT e inicia sesión de nuevo.",
    },
    CallbackCopy {
        lang: "fr",
        ok_title: "Connecté",
        ok_detail: "GOAT est connecté à {server}.",
        ok_next: "Vous pouvez fermer cet onglet et revenir à GOAT.",
        fail_title: "La connexion n\u{2019}a pas abouti",
        fail_next: "Revenez dans GOAT et reconnectez-vous.",
    },
    CallbackCopy {
        lang: "pt-BR",
        ok_title: "Conectado",
        ok_detail: "O GOAT está conectado a {server}.",
        ok_next: "Você pode fechar esta aba e voltar ao GOAT.",
        fail_title: "O login não foi concluído",
        fail_next: "Volte ao GOAT e faça login novamente.",
    },
    CallbackCopy {
        lang: "ru",
        ok_title: "Вход выполнен",
        ok_detail: "GOAT подключён к {server}.",
        ok_next: "Можно закрыть эту вкладку и вернуться в GOAT.",
        fail_title: "Вход не завершён",
        fail_next: "Вернитесь в GOAT и войдите снова.",
    },
];

/// The highest-weighted `Accept-Language` entry GOAT has words for (by its primary subtag, ties in
/// header order, `q=0` never), else English.
pub(crate) fn callback_copy(headers: &HeaderMap) -> &'static CallbackCopy {
    let accept = headers
        .get(header::ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let mut best: Option<(f32, &'static CallbackCopy)> = None;
    for entry in accept.split(',') {
        let mut parts = entry.split(';');
        let primary = parts
            .next()
            .unwrap_or("")
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let weight = parts
            .find_map(|p| p.trim().strip_prefix("q="))
            .map_or(Some(1.0), |q| q.trim().parse::<f32>().ok())
            .filter(|q| q.is_finite() && *q > 0.0);
        let (Some(weight), Some(copy)) = (
            weight,
            CALLBACK_COPY
                .iter()
                .find(|c| c.lang.split('-').next() == Some(primary.as_str())),
        ) else {
            continue;
        };
        if best.is_none_or(|(w, _)| weight > w) {
            best = Some((weight, copy));
        }
    }
    best.map_or(&CALLBACK_COPY[0], |(_, copy)| copy)
}

/// A check in a circle (signed in) or a bar in a circle (did not finish); ink only, no color.
const MARK_OK: &str = "<svg viewBox=\"0 0 40 40\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><circle cx=\"20\" cy=\"20\" r=\"18\"/><path d=\"M13 20.5l4.5 4.5L27 15.5\"/></svg>";
const MARK_FAILED: &str = "<svg viewBox=\"0 0 40 40\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.75\" stroke-linecap=\"round\" aria-hidden=\"true\"><circle cx=\"20\" cy=\"20\" r=\"18\"/><path d=\"M14 20h12\"/></svg>";

pub(crate) fn callback_page(
    copy: &CallbackCopy,
    ok: bool,
    server: Option<&str>,
    message: &str,
) -> Response {
    let (title, mark, next) = if ok {
        (copy.ok_title, MARK_OK, copy.ok_next)
    } else {
        (copy.fail_title, MARK_FAILED, copy.fail_next)
    };
    let detail = match (ok, server) {
        (true, Some(server)) => copy.ok_detail.replace(
            "{server}",
            &format!("<strong>{}</strong>", escape_html(server)),
        ),
        _ => escape_html(message),
    };
    let lang = copy.lang;
    let body = format!(
        "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"light dark\"><meta name=\"robots\" content=\"noindex\"><title>GOAT \u{b7} {title}</title><style>{CALLBACK_STYLE}</style></head><body><main><p class=\"brand\">GOAT 2</p>{mark}<h1>{title}</h1><p class=\"detail\">{detail}</p><p class=\"next\">{next}</p></main></body></html>"
    );
    let status = if ok {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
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
        "default-src 'none'; style-src {}; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        callback_style_hash()
    );
    // The hash is base64 (ASCII), so this never fails; if it ever did, the page stays unstyled
    // under the strictest policy rather than going out without one.
    let csp = HeaderValue::from_str(&csp).unwrap_or_else(|_| {
        HeaderValue::from_static(
            "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        )
    });
    h.insert(header::CONTENT_SECURITY_POLICY, csp);
    resp
}

async fn get_callback(
    State(s): State<McpOAuthHttpState>,
    headers: HeaderMap,
    Query(cb): Query<McpOAuthCallback>,
) -> Response {
    let copy = callback_copy(&headers);
    let raw_state = cb.state.clone();
    let mobile_scheme = raw_state
        .as_deref()
        .and_then(|st| s.api.take_mobile_return_scheme(st))
        .filter(|scheme| goat2_contracts::is_valid_mobile_oauth_scheme(scheme));
    // Only this host's own sign-ins return here: a relayed one returns to its own listener.
    let outcome = s.api.complete_login(cb).await;
    if let (Some(scheme), Some(state)) = (mobile_scheme, raw_state) {
        // Security invariant (P1-8 / P1-6): mobile deep-link return carries state + result ONLY,
        // never tokens or authorization codes, with Cache-Control: no-store.
        let result = match &outcome {
            Ok(_) => "ok",
            Err(McpOAuthErrorCode::AccessDenied) => "cancelled",
            Err(_) => "error",
        };
        let encoded_state: String =
            url::form_urlencoded::byte_serialize(state.as_bytes()).collect();
        let location =
            format!("{scheme}://oauth/connector-callback?state={encoded_state}&result={result}");
        if let Ok(loc) = HeaderValue::from_str(&location) {
            let mut resp = StatusCode::FOUND.into_response();
            attach_no_store_headers(&mut resp);
            let h = resp.headers_mut();
            h.insert(header::LOCATION, loc);
            h.insert(
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            );
            return resp;
        }
    }
    match outcome {
        Ok(server) => callback_page(copy, true, Some(&server), ""),
        Err(code) => callback_page(copy, false, None, code.message()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use goat2_contracts::{McpOAuthLoginResponse, McpOAuthStatusResponse};
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeApi {
        redirects: Mutex<Vec<String>>,
        callbacks: Mutex<Vec<McpOAuthCallback>>,
    }

    #[async_trait]
    impl McpOAuthApi for FakeApi {
        fn status(&self) -> McpOAuthStatusResponse {
            McpOAuthStatusResponse::default()
        }
        async fn begin_login(
            &self,
            req: McpOAuthLoginRequest,
            redirect_uri: &str,
        ) -> Result<McpOAuthLoginResponse, McpOAuthErrorCode> {
            req.validate()?;
            self.redirects.lock().unwrap().push(redirect_uri.to_owned());
            Ok(McpOAuthLoginResponse {
                server: req.server,
                authorization_url: "https://auth.example/authorize?x=1".into(),
                expires_at_ms: 1,
            })
        }
        async fn complete_login(&self, cb: McpOAuthCallback) -> Result<String, McpOAuthErrorCode> {
            let ok = cb.state.as_deref() == Some("good");
            self.callbacks.lock().unwrap().push(cb);
            if ok {
                Ok("linear<b>".into())
            } else {
                Err(McpOAuthErrorCode::InvalidState)
            }
        }
        async fn revoke(&self, _server: &str) -> Result<(), McpOAuthErrorCode> {
            Ok(())
        }
    }

    /// Serves the routes (without http_guard, which has its own tests) on a loopback port.
    struct App(String);

    async fn app(api: Arc<FakeApi>) -> App {
        let guard = HttpGuard::new(crate::http_guard::HttpGuardConfig::base(Some(4123), false));
        let router = router(api, "ui-token-0123456789".into(), guard, None);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        App(format!("http://{addr}"))
    }

    impl App {
        async fn oneshot(
            &self,
            r: (&str, &str, Option<&str>, &str),
        ) -> Result<reqwest::Response, ()> {
            let (method, uri, token, body) = r;
            let mut b = reqwest::Client::new()
                .request(method.parse().unwrap(), format!("{}{uri}", self.0))
                .header("content-type", "application/json")
                .body(body.to_owned());
            if let Some(t) = token {
                b = b.header("authorization", format!("Bearer {t}"));
            }
            Ok(b.send().await.unwrap())
        }
    }

    fn req<'a>(
        method: &'a str,
        uri: &'a str,
        token: Option<&'a str>,
        body: &'a str,
    ) -> (&'a str, &'a str, Option<&'a str>, &'a str) {
        (method, uri, token, body)
    }

    #[tokio::test]
    async fn management_routes_need_the_ui_token() {
        let api = Arc::new(FakeApi::default());
        for (method, path) in [
            ("GET", MCP_OAUTH_STATUS_PATH),
            ("POST", MCP_OAUTH_LOGIN_PATH),
            ("POST", MCP_OAUTH_REVOKE_PATH),
        ] {
            let resp = app(api.clone())
                .await
                .oneshot(req(method, path, Some("wrong"), "{\"server\":\"linear\"}"))
                .await
                .unwrap();
            assert_eq!(resp.status(), 401, "{path}");
        }
        assert!(api.redirects.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn login_uses_the_loopback_ip_redirect_and_refuses_bad_bodies() {
        let api = Arc::new(FakeApi::default());
        let resp = app(api.clone())
            .await
            .oneshot(req(
                "POST",
                MCP_OAUTH_LOGIN_PATH,
                Some("ui-token-0123456789"),
                "{\"server\":\"linear\"}",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers()["cache-control"], "no-store");
        assert_eq!(
            api.redirects.lock().unwrap().as_slice(),
            ["http://127.0.0.1:4123/api/mcp/oauth/callback"]
        );
        for bad in [
            "{\"server\":\"linear\",\"clientSecret\":\"x\"}",
            "not json",
            "{\"server\":\"../x\"}",
        ] {
            let resp = app(api.clone())
                .await
                .oneshot(req(
                    "POST",
                    MCP_OAUTH_LOGIN_PATH,
                    Some("ui-token-0123456789"),
                    bad,
                ))
                .await
                .unwrap();
            assert_eq!(resp.status(), 400, "{bad}");
        }
    }

    #[tokio::test]
    async fn callback_page_escapes_names_sends_no_referrer_and_runs_no_script() {
        let api = Arc::new(FakeApi::default());
        let resp = app(api.clone())
            .await
            .oneshot(req(
                "GET",
                "/api/mcp/oauth/callback?state=good&code=c0de-canary&iss=x",
                None,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers()["referrer-policy"], "no-referrer");
        assert!(
            resp.headers()["content-security-policy"]
                .to_str()
                .unwrap()
                .starts_with("default-src 'none'")
        );
        let html = resp.text().await.unwrap();
        assert!(html.contains("linear&lt;b&gt;"));
        assert!(!html.contains("c0de-canary") && !html.contains("<script"));
        // The one inline style is the one the policy allows by hash; the page themes for dark too.
        let style = html
            .split("<style>")
            .nth(1)
            .and_then(|rest| rest.split("</style>").next())
            .unwrap();
        assert_eq!(style, CALLBACK_STYLE);
        assert!(style.contains("prefers-color-scheme:dark"));
        assert!(html.contains("<h1>Signed in</h1>") && html.contains("lang=\"en\""));
        assert_eq!(
            api.callbacks.lock().unwrap()[0].code.as_deref(),
            Some("c0de-canary")
        );

        let resp = app(api)
            .await
            .oneshot(req(
                "GET",
                "/api/mcp/oauth/callback?state=forged&code=x",
                None,
                "",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), 400);
        let html = resp.text().await.unwrap();
        assert!(html.contains("Sign-in didn\u{2019}t finish") && !html.contains("<script"));
    }

    #[tokio::test]
    async fn callback_page_allows_only_its_own_style_by_hash_and_speaks_the_browser_language() {
        use base64::Engine as _;
        use sha2::Digest as _;
        let api = Arc::new(FakeApi::default());
        let app = app(api).await;
        let resp = reqwest::Client::new()
            .get(format!(
                "{}/api/mcp/oauth/callback?state=good&code=c",
                app.0
            ))
            .header("accept-language", "ko-KR,ko;q=0.9,en;q=0.8")
            .send()
            .await
            .unwrap();
        let csp = resp.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .to_owned();
        let hash = base64::engine::general_purpose::STANDARD
            .encode(sha2::Sha256::digest(CALLBACK_STYLE.as_bytes()));
        assert!(csp.starts_with("default-src 'none'"), "{csp}");
        assert!(csp.contains(&format!("style-src 'sha256-{hash}'")), "{csp}");
        assert!(
            !csp.contains("unsafe-inline") && !csp.contains("script-src"),
            "{csp}"
        );
        let html = resp.text().await.unwrap();
        assert!(html.contains("lang=\"ko\"") && html.contains("<h1>로그인했습니다</h1>"));
        if let Some(dir) = std::env::var_os("CALLBACK_DUMP") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::write(dir.join("callback-ok-ko.html"), &html).unwrap();
            let en = callback_copy(&HeaderMap::new());
            for (name, ok, msg) in [
                ("callback-ok-en.html", true, ""),
                (
                    "callback-failed-en.html",
                    false,
                    McpOAuthErrorCode::AccessDenied.message(),
                ),
            ] {
                let page = callback_page(en, ok, ok.then_some("linear"), msg);
                let body = axum::body::to_bytes(page.into_body(), 1 << 20)
                    .await
                    .unwrap();
                std::fs::write(dir.join(name), body).unwrap();
            }
        }
        // An unknown language falls back to English.
        assert_eq!(
            callback_copy(&HeaderMap::from_iter([(
                header::ACCEPT_LANGUAGE,
                HeaderValue::from_static("xx-YY"),
            )]))
            .lang,
            "en"
        );
        let pt = HeaderMap::from_iter([(
            header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("pt-BR,pt;q=0.9"),
        )]);
        assert_eq!(callback_copy(&pt).lang, "pt-BR");
        // Weights win over order, and q=0 means "not this one".
        let weighted = HeaderMap::from_iter([(
            header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("de;q=0.2, ja;q=0.9, ko;q=0"),
        )]);
        assert_eq!(callback_copy(&weighted).lang, "ja");
        let refused =
            HeaderMap::from_iter([(header::ACCEPT_LANGUAGE, HeaderValue::from_static("ko;q=0"))]);
        assert_eq!(callback_copy(&refused).lang, "en");
    }
}
