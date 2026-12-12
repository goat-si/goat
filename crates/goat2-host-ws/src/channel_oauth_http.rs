//! Loopback HTTP callback route (`GET /api/channels/oauth/callback`) for 1-click Slack/Discord
//! channel OAuth handoffs.
//!
//! Security invariants:
//! - Checks the server-enforced `bot_channels_enabled()` gate FIRST (503 `bot_channels_disabled`).
//! - Rejects duplicate `state`, `state_ref`, `handoff`, `error`, or `platform` query parameters (400).
//! - A provider `error` is shown as a cancellation only after the host recognised the transaction
//!   (`state` or the bridge's `state_ref`); an unknown transaction is an invalid-state page (#5554).
//! - Renders a zero-JS Recessed Precision HTML page with `Cache-Control: no-store`,
//!   `Referrer-Policy: no-referrer`, and `Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'`.

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use goat2_host_kit::http_guard::CHANNEL_OAUTH_CALLBACK_PATH;
use goat2_host_ports::api::{
    ChannelOAuthCallbackApi, ChannelOAuthCallbackError, ChannelOAuthCallbackQuery, WsHost,
};

use crate::account_http::attach_no_store_headers;

const CSP_HEADER: &str = "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
const PAGE_STYLE: &str = ":root{color-scheme:light dark;--surface-shell:#F5F5F5;--surface-well:#FFFFFF;--fg-primary:#0B0B0C;--fg-muted:#5F5F66;--border-subtle:#E4E4E7}@media (prefers-color-scheme:dark){:root{--surface-shell:#070708;--surface-well:#0B0B0C;--fg-primary:#F4F4F5;--fg-muted:#A1A1AA;--border-subtle:#27272A}}*{box-sizing:border-box}html,body{height:100%;margin:0}body{display:grid;place-items:center;padding:24px;background:var(--surface-shell);color:var(--fg-primary);font:15px/1.55 -apple-system,BlinkMacSystemFont,\"Segoe UI\",system-ui,sans-serif;overflow-wrap:anywhere}main{width:100%;max-width:400px;padding:32px 28px;border:1px solid var(--border-subtle);border-radius:16px;background:var(--surface-well);text-align:center}.brand{margin:0 0 20px;color:var(--fg-muted);font-size:12px;font-weight:600;letter-spacing:.08em;text-transform:uppercase}svg{display:block;margin:0 auto 16px;width:40px;height:40px;color:var(--fg-primary)}h1{margin:0 0 8px;font-size:20px;font-weight:600;letter-spacing:-.01em}p{margin:0}.detail{color:var(--fg-primary)}.next{margin-top:16px;padding-top:16px;border-top:1px solid var(--border-subtle);color:var(--fg-muted);font-size:13px}.code{margin-top:10px;color:var(--fg-muted);font-size:12px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace}";
const MARK_OK: &str = "<svg viewBox=\"0 0 40 40\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><circle cx=\"20\" cy=\"20\" r=\"18\"/><path d=\"M13 20.5l4.5 4.5L27 15.5\"/></svg>";
const MARK_FAIL: &str = "<svg viewBox=\"0 0 40 40\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.75\" stroke-linecap=\"round\" aria-hidden=\"true\"><circle cx=\"20\" cy=\"20\" r=\"18\"/><path d=\"M14 20h12\"/></svg>";

struct WsHostGateAdapter(Arc<dyn WsHost>);

#[async_trait::async_trait]
impl ChannelOAuthCallbackApi for WsHostGateAdapter {
    fn bot_channels_enabled(&self) -> bool {
        self.0.serves_bot_channels()
    }

    async fn complete_loopback_callback(
        &self,
        _query: ChannelOAuthCallbackQuery,
    ) -> Result<String, ChannelOAuthCallbackError> {
        if !self.0.serves_bot_channels() {
            return Err(ChannelOAuthCallbackError::Disabled);
        }
        Err(ChannelOAuthCallbackError::Upstream(
            "Channel OAuth callback handler is not configured on this host.".into(),
        ))
    }
}

/// Mounts `/api/channels/oauth/callback` using an explicit [`ChannelOAuthCallbackApi`].
pub fn router(api: Arc<dyn ChannelOAuthCallbackApi>) -> Router {
    Router::new()
        .route(CHANNEL_OAUTH_CALLBACK_PATH, get(get_callback))
        .with_state(api)
}

/// Mounts `/api/channels/oauth/callback` backed by [`WsHost::channel_oauth_callback_api`] or
/// the fail-closed [`WsHost::serves_bot_channels`] gate adapter when unconfigured.
pub fn router_for_ws_host(host: Arc<dyn WsHost>) -> Router {
    let api = host
        .channel_oauth_callback_api()
        .unwrap_or_else(|| Arc::new(WsHostGateAdapter(host)));
    router(api)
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

fn html_page(
    status: StatusCode,
    ok: bool,
    title: &str,
    detail: &str,
    next: &str,
    code: Option<&str>,
) -> Response {
    let mark = if ok { MARK_OK } else { MARK_FAIL };
    let code_line = code
        .map(|c| format!("<p class=\"code\">{}</p>", escape_html(c)))
        .unwrap_or_default();
    let safe_title = escape_html(title);
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"light dark\"><meta name=\"robots\" content=\"noindex\"><title>GOAT · {safe_title}</title><style>{PAGE_STYLE}</style></head><body><main><p class=\"brand\">GOAT 2</p>{mark}<h1>{safe_title}</h1><p class=\"detail\">{detail}</p>{code_line}<p class=\"next\">{}</p></main></body></html>",
        escape_html(next)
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
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP_HEADER),
    );
    resp
}

fn parse_callback_query(raw_query: &str) -> Result<ChannelOAuthCallbackQuery, &'static str> {
    let (mut state, mut state_ref, mut handoff, mut platform, mut error) =
        (None, None, None, None, None);
    for (k, v) in url::form_urlencoded::parse(raw_query.as_bytes()) {
        let slot = match k.as_ref() {
            "state" => (&mut state, "state"),
            "state_ref" => (&mut state_ref, "state_ref"),
            "handoff" => (&mut handoff, "handoff"),
            "platform" => (&mut platform, "platform"),
            "error" => (&mut error, "error"),
            _ => continue,
        };
        if slot.0.replace(v.into_owned()).is_some() {
            return Err(slot.1);
        }
    }
    Ok(ChannelOAuthCallbackQuery {
        state,
        state_ref,
        handoff,
        platform,
        error,
    })
}

async fn get_callback(State(api): State<Arc<dyn ChannelOAuthCallbackApi>>, uri: Uri) -> Response {
    if !api.bot_channels_enabled() {
        return html_page(
            StatusCode::SERVICE_UNAVAILABLE,
            false,
            "Bot channels disabled",
            "Bot channel onboarding is currently disabled on this GOAT host.",
            "Return to GOAT to review channel settings.",
            Some("bot_channels_disabled"),
        );
    }

    let query = match parse_callback_query(uri.query().unwrap_or("")) {
        Ok(q) => q,
        Err(dup) => {
            return html_page(
                StatusCode::BAD_REQUEST,
                false,
                "Invalid callback request",
                &format!("Duplicate query parameter '{dup}' is not allowed."),
                "Return to GOAT and restart channel sign-in.",
                Some("duplicate_query_param"),
            );
        }
    };

    match api.complete_loopback_callback(query).await {
        Ok(label) => {
            let safe_label = escape_html(&label);
            html_page(
                StatusCode::OK,
                true,
                "Channel connected",
                &format!("GOAT is connected to <strong>{safe_label}</strong>."),
                "You can close this tab and return to GOAT.",
                None,
            )
        }
        Err(ChannelOAuthCallbackError::Disabled) => html_page(
            StatusCode::SERVICE_UNAVAILABLE,
            false,
            "Bot channels disabled",
            "Bot channel onboarding is currently disabled on this GOAT host.",
            "Return to GOAT to review channel settings.",
            Some("bot_channels_disabled"),
        ),
        Err(ChannelOAuthCallbackError::Denied) => html_page(
            StatusCode::BAD_REQUEST,
            false,
            "Connection canceled",
            "Channel authorization did not complete.",
            "You can close this tab and try again in GOAT.",
            Some("oauth_denied"),
        ),
        Err(ChannelOAuthCallbackError::InvalidState) => html_page(
            StatusCode::BAD_REQUEST,
            false,
            "Session expired or invalid",
            "This sign-in link has already been used or expired.",
            "Return to GOAT and start a fresh connection.",
            Some("invalid_state"),
        ),
        Err(ChannelOAuthCallbackError::InvalidRequest(msg)) => html_page(
            StatusCode::BAD_REQUEST,
            false,
            "Invalid callback request",
            &escape_html(&msg),
            "Return to GOAT and try connecting again.",
            Some("invalid_request"),
        ),
        Err(ChannelOAuthCallbackError::Upstream(msg)) => html_page(
            StatusCode::BAD_GATEWAY,
            false,
            "Connection could not finish",
            &escape_html(&msg),
            "Return to GOAT and try connecting again.",
            Some("bridge_error"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeApi {
        enabled: bool,
        calls: Mutex<Vec<ChannelOAuthCallbackQuery>>,
    }

    #[async_trait::async_trait]
    impl ChannelOAuthCallbackApi for FakeApi {
        fn bot_channels_enabled(&self) -> bool {
            self.enabled
        }

        async fn complete_loopback_callback(
            &self,
            query: ChannelOAuthCallbackQuery,
        ) -> Result<String, ChannelOAuthCallbackError> {
            self.calls.lock().unwrap().push(query.clone());
            // Like the host: find the transaction first, then believe a provider error, then redeem.
            if query.state.is_none() && query.state_ref.is_none() {
                return Err(ChannelOAuthCallbackError::InvalidRequest(
                    "Missing OAuth state".into(),
                ));
            }
            let known = query.state.as_deref() == Some("good-state")
                || query.state_ref.as_deref() == Some("good-ref");
            if !known {
                return Err(ChannelOAuthCallbackError::InvalidState);
            }
            if query.error.is_some() {
                return Err(ChannelOAuthCallbackError::Denied);
            }
            match query.handoff {
                Some(_) => Ok("Acme <Workspace>".into()),
                None => Err(ChannelOAuthCallbackError::InvalidRequest(
                    "Missing OAuth handoff code".into(),
                )),
            }
        }
    }

    async fn serve(api: Arc<FakeApi>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = router(api);
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn gate_off_returns_503_with_no_store_and_zero_js_csp() {
        let api = Arc::new(FakeApi {
            enabled: false,
            calls: Mutex::default(),
        });
        let base = serve(api.clone()).await;
        let resp = reqwest::get(format!(
            "{base}/api/channels/oauth/callback?state=good-state&handoff=h1&platform=slack"
        ))
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(resp.headers()["cache-control"], "no-store");
        assert_eq!(resp.headers()["referrer-policy"], "no-referrer");
        assert_eq!(resp.headers()["content-security-policy"], CSP_HEADER);
        let body = resp.text().await.unwrap();
        assert!(body.contains("bot_channels_disabled"));
        assert!(!body.contains("<script"));
        assert!(api.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn duplicate_query_params_return_400_before_completion() {
        let api = Arc::new(FakeApi {
            enabled: true,
            calls: Mutex::default(),
        });
        let base = serve(api.clone()).await;
        for query in [
            "state=a&state=b&handoff=h1",
            "state_ref=a&state_ref=b&handoff=h1",
            "state=a&handoff=h1&handoff=h2",
            "state=a&handoff=h1&error=x&error=y",
            "state=a&handoff=h1&platform=slack&platform=discord",
        ] {
            let resp = reqwest::get(format!("{base}/api/channels/oauth/callback?{query}"))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{query}");
            assert_eq!(resp.headers()["cache-control"], "no-store");
            let body = resp.text().await.unwrap();
            assert!(body.contains("duplicate_query_param"));
            assert!(!body.contains("<script"));
        }
        assert!(api.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn valid_callback_completes_and_renders_csp_hardened_escaped_html() {
        let api = Arc::new(FakeApi {
            enabled: true,
            calls: Mutex::default(),
        });
        let base = serve(api.clone()).await;
        let resp = reqwest::get(format!(
            "{base}/api/channels/oauth/callback?state=good-state&handoff=secret-handoff-canary&platform=slack"
        ))
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()["cache-control"], "no-store");
        assert_eq!(resp.headers()["pragma"], "no-cache");
        assert_eq!(resp.headers()["referrer-policy"], "no-referrer");
        assert_eq!(resp.headers()["x-frame-options"], "DENY");
        let csp = resp.headers()["content-security-policy"].to_str().unwrap();
        assert!(csp.starts_with("default-src 'none'; style-src 'unsafe-inline'"));
        assert!(!csp.contains("script-src"));
        let body = resp.text().await.unwrap();
        assert!(body.contains("Acme &lt;Workspace&gt;"));
        assert!(!body.contains("secret-handoff-canary"));
        assert!(!body.contains("good-state"));
        assert!(!body.contains("<script"));
        assert_eq!(api.calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn bridge_state_ref_callback_reaches_the_host_and_completes() {
        let api = Arc::new(FakeApi {
            enabled: true,
            calls: Mutex::default(),
        });
        let base = serve(api.clone()).await;
        // The channels bridge's loopback redirect: handoff + platform + state_ref, no host state (#5583).
        let resp = reqwest::get(format!(
            "{base}/api/channels/oauth/callback?handoff=secret-handoff-canary&platform=slack&state_ref=good-ref"
        ))
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.text().await.unwrap();
        assert!(body.contains("Channel connected"));
        assert!(!body.contains("good-ref") && !body.contains("secret-handoff-canary"));
        let calls = api.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].state_ref.as_deref(), Some("good-ref"));
        assert_eq!(calls[0].state, None);
        assert!(!format!("{:?}", calls[0]).contains("good-ref"));
    }

    #[tokio::test]
    async fn provider_error_is_a_cancellation_only_for_a_transaction_the_host_knows() {
        let api = Arc::new(FakeApi {
            enabled: true,
            calls: Mutex::default(),
        });
        let base = serve(api.clone()).await;
        for (query, code) in [
            ("error=access_denied&state=qa-wrong-state", "invalid_state"),
            (
                "error=access_denied&state_ref=qa-wrong-ref&platform=slack",
                "invalid_state",
            ),
            ("error=access_denied", "invalid_request"),
        ] {
            let resp = reqwest::get(format!("{base}/api/channels/oauth/callback?{query}"))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{query}");
            let body = resp.text().await.unwrap();
            assert!(body.contains(code), "{query}: {body}");
            assert!(!body.contains("Connection canceled"), "{query}");
        }
        let resp = reqwest::get(format!(
            "{base}/api/channels/oauth/callback?error=access_denied&state_ref=good-ref&platform=slack"
        ))
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body = resp.text().await.unwrap();
        assert!(body.contains("Connection canceled") && body.contains("oauth_denied"));
        assert_eq!(
            api.calls.lock().unwrap().len(),
            4,
            "every callback asks the host"
        );
    }
}
