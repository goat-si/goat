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
//! local to this machine: the redirect goes to this host's loopback port, which a browser on
//! another machine cannot reach, so a remote host's servers are signed in on that host.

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
use crate::http_guard::HttpGuard;

const MAX_BODY_BYTES: usize = 16 * 1024;

#[derive(Clone)]
struct McpOAuthHttpState {
    api: Arc<dyn McpOAuthApi>,
    ui_token: String,
    http_guard: HttpGuard,
}

/// The `/api/mcp/oauth/*` router.
pub fn router(api: Arc<dyn McpOAuthApi>, ui_token: String, http_guard: HttpGuard) -> Router {
    let state = McpOAuthHttpState {
        api,
        ui_token,
        http_guard,
    };
    Router::new()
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
        .route(MCP_OAUTH_CALLBACK_PATH, get(get_callback))
        .with_state(state)
}

async fn preflight_get(State(s): State<McpOAuthHttpState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &s.http_guard,
        &headers,
        "GET, OPTIONS",
        "Authorization, Content-Type",
    )
}

async fn preflight_post(State(s): State<McpOAuthHttpState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &s.http_guard,
        &headers,
        "POST, OPTIONS",
        "Authorization, Content-Type",
    )
}

fn finish(s: &McpOAuthHttpState, headers: &HeaderMap, mut resp: Response) -> Response {
    attach_no_store_headers(&mut resp);
    attach_origin_cors(&s.http_guard, headers, &mut resp);
    resp
}

fn unauthorized(s: &McpOAuthHttpState, headers: &HeaderMap) -> Response {
    finish(
        s,
        headers,
        json_response(
            StatusCode::UNAUTHORIZED,
            json!({"code": "unauthorized", "message": "Missing or invalid host UI bearer token."}),
        ),
    )
}

fn status_for(code: McpOAuthErrorCode) -> StatusCode {
    match code {
        McpOAuthErrorCode::InvalidRequest | McpOAuthErrorCode::NotHttpServer => {
            StatusCode::BAD_REQUEST
        }
        McpOAuthErrorCode::Store => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::BAD_GATEWAY,
    }
}

fn oauth_error(s: &McpOAuthHttpState, headers: &HeaderMap, code: McpOAuthErrorCode) -> Response {
    finish(
        s,
        headers,
        json_response(status_for(code), McpOAuthErrorBody::from(code)),
    )
}

async fn read_json<T: serde::de::DeserializeOwned>(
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
fn redirect_uri(s: &McpOAuthHttpState) -> Option<String> {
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
    match s.api.begin_login(req, &redirect).await {
        Ok(started) => finish(&s, &headers, json_response(StatusCode::OK, started)),
        Err(code) => oauth_error(&s, &headers, code),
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
    match s.api.revoke(&req.server).await {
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

fn callback_page(ok: bool, server: Option<&str>, message: &str) -> Response {
    let title = if ok { "Signed in" } else { "Sign-in failed" };
    let detail = match (ok, server) {
        (true, Some(server)) => format!(
            "GOAT is connected to {}. You can close this tab and return to GOAT.",
            escape_html(server)
        ),
        _ => escape_html(message),
    };
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light dark\"><title>GOAT · {title}</title></head><body><main><p><strong>GOAT 2</strong></p><h1>{title}</h1><p>{detail}</p></main></body></html>"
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
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
    );
    resp
}

async fn get_callback(
    State(s): State<McpOAuthHttpState>,
    Query(cb): Query<McpOAuthCallback>,
) -> Response {
    match s.api.complete_login(cb).await {
        Ok(server) => callback_page(true, Some(&server), ""),
        Err(code) => callback_page(false, None, code.message()),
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
        let router = router(api, "ui-token-0123456789".into(), guard);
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
    }
}
