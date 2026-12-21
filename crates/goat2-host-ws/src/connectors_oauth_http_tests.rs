use super::*;
use crate::api::WsHost;
use crate::connectors_http::phone_router_with_bound_port;
use crate::http_guard::{HttpGuard, HttpGuardConfig};
use async_trait::async_trait;
use goat2_contracts::{
    CONNECTORS_OAUTH_COMPLETE_PATH, CONNECTORS_OAUTH_LOGIN_PATH, McpOAuthLoginResponse,
    McpOAuthStatusResponse,
};
use goat2_host_ports::mcp_oauth::McpOAuthApi;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

struct RecordingOAuthApi {
    redirects: Mutex<Vec<String>>,
    callbacks: Mutex<Vec<McpOAuthCallback>>,
    mobile_schemes: Mutex<HashMap<String, String>>,
}

impl Default for RecordingOAuthApi {
    fn default() -> Self {
        Self {
            redirects: Mutex::new(Vec::new()),
            callbacks: Mutex::new(Vec::new()),
            mobile_schemes: Mutex::new(HashMap::new()),
        }
    }
}

#[async_trait]
impl McpOAuthApi for RecordingOAuthApi {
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
        let state = "state-6778-live-canary";
        if req.return_to_mobile_app
            && let Some(scheme) = req.mobile_scheme
        {
            self.mobile_schemes
                .lock()
                .unwrap()
                .insert(state.to_owned(), scheme);
        }
        let encoded_redirect: String =
            url::form_urlencoded::byte_serialize(redirect_uri.as_bytes()).collect();
        Ok(McpOAuthLoginResponse {
            server: req.server,
            authorization_url: format!(
                "https://mcp.notion.com/authorize?redirect_uri={encoded_redirect}&state={state}"
            ),
            expires_at_ms: 1_900_000_000_000,
        })
    }

    async fn complete_login(&self, cb: McpOAuthCallback) -> Result<String, McpOAuthErrorCode> {
        let ok = cb.state.as_deref() == Some("state-6778-live-canary")
            && cb.error.is_none()
            && cb.code.as_deref().is_some_and(|c| !c.is_empty());
        self.callbacks.lock().unwrap().push(cb.clone());
        if cb.error.is_some() {
            return Err(McpOAuthErrorCode::AccessDenied);
        }
        if ok {
            Ok("notion".to_owned())
        } else {
            Err(McpOAuthErrorCode::InvalidState)
        }
    }

    async fn revoke(&self, _server: &str) -> Result<(), McpOAuthErrorCode> {
        Ok(())
    }

    fn take_mobile_return_scheme(&self, state: &str) -> Option<String> {
        self.mobile_schemes.lock().unwrap().remove(state)
    }
}

struct StubPhoneHost {
    oauth: Arc<RecordingOAuthApi>,
    store: Arc<dyn goat2_host_store::ThreadStore>,
}

#[async_trait]
impl WsHost for StubPhoneHost {
    fn mcp_oauth_api(&self) -> Option<Arc<dyn McpOAuthApi>> {
        Some(self.oauth.clone())
    }
    fn ui_token(&self) -> String {
        "tok-6778-secret".to_owned()
    }
    fn store(&self) -> Arc<dyn goat2_host_store::ThreadStore> {
        self.store.clone()
    }
    fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<goat2_host_ports::api::CardUpdate> {
        tokio::sync::broadcast::channel(1).1
    }
    fn watch_thread(
        &self,
        _: &goat2_contracts::ThreadId,
    ) -> (
        tokio::sync::broadcast::Receiver<goat2_host_ports::api::ThreadLive>,
        Vec<goat2_host_ports::api::StreamingItem>,
    ) {
        (tokio::sync::broadcast::channel(1).1, Vec::new())
    }
    fn live_streams(&self, _: &goat2_contracts::ThreadId, _: &[u64]) -> HashSet<u64> {
        HashSet::new()
    }
    fn running_items(&self, _: &goat2_contracts::ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(
        &self,
        _: &goat2_contracts::ThreadId,
        _: &Arc<goat2_contracts::TurnItem>,
    ) -> bool {
        false
    }
    async fn command(
        &self,
        _: goat2_contracts::ClientFrame,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        Ok(goat2_contracts::CommandValue::default())
    }
    fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
        Vec::new()
    }
    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(tokio::sync::watch::channel(Vec::new()).1)
    }
    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }
    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
}

fn test_host() -> (
    Arc<StubPhoneHost>,
    Arc<RecordingOAuthApi>,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (lane_store, _) = goat2_host_store::LaneAStore::open_unsynced(dir.path()).expect("store");
    let store: Arc<dyn goat2_host_store::ThreadStore> = Arc::new(lane_store);
    let oauth = Arc::new(RecordingOAuthApi::default());
    let host = Arc::new(StubPhoneHost {
        oauth: oauth.clone(),
        store,
    });
    (host, oauth, dir)
}

#[test]
fn validate_mobile_https_redirect_uri_strictly_filters_malformed_and_unsafe_urls() {
    for valid in [
        "https://relay.example.com/oauth/callback",
        "https://mac.tail1234.ts.net/api/mcp/oauth/callback",
        "https://oauth.example.com:8443/callback",
    ] {
        assert_eq!(
            validate_mobile_https_redirect_uri(valid).as_deref(),
            Some(valid),
            "expected valid HTTPS redirect {valid}"
        );
    }

    for rejected in [
        "",
        "   ",
        "http://relay.example.com/oauth/callback",
        "http://127.0.0.1:4123/api/mcp/oauth/callback",
        "https://",
        "https://pen.local/api/mcp/oauth/callback",
        "https://PEN.LOCAL/cb",
        "https://user:pass@relay.example.com/cb",
        "https://user@relay.example.com/cb",
        "https://relay.example.com/cb?extra=1",
        "https://relay.example.com/cb#frag",
        "https://relay.example.com/cb with space",
        "https://relay.example.com/cb\r\nX-Test: 1",
        "goat2-native://oauth/connector-callback",
    ] {
        assert_eq!(
            validate_mobile_https_redirect_uri(rejected),
            None,
            "expected invalid redirect {rejected:?} to be rejected"
        );
    }
}

#[test]
fn resolve_phone_oauth_redirect_follows_priority_and_falls_back_safely() {
    // 1. Valid HTTPS env override wins over bound/guard/disk ports.
    let mut disk_called = false;
    let hosted = resolve_phone_oauth_redirect(
        Some("https://relay.example.com/cb"),
        Some(45678),
        Some(45679),
        || {
            disk_called = true;
            Some(45680)
        },
    )
    .expect("hosted redirect");
    assert_eq!(hosted.uri, "https://relay.example.com/cb");
    assert_eq!(hosted.mode, PhoneOAuthCallbackMode::HostedHttps);
    assert!(!disk_called, "valid env override must not touch disk");

    // 2. Malformed/unsafe env override is ignored and falls back to bound loopback port.
    let fallback = resolve_phone_oauth_redirect(
        Some("https://user:pass@evil.example/cb"),
        Some(45678),
        None,
        || None,
    )
    .expect("loopback fallback");
    assert_eq!(
        fallback.uri,
        format!("http://127.0.0.1:45678{MCP_OAUTH_CALLBACK_PATH}")
    );
    assert_eq!(fallback.mode, PhoneOAuthCallbackMode::HostLoopback);

    // 3. Zero ports are skipped in favor of guard_port / disk_port.
    let from_guard = resolve_phone_oauth_redirect(None, Some(0), Some(45679), || Some(45680))
        .expect("guard port");
    assert_eq!(
        from_guard.uri,
        format!("http://127.0.0.1:45679{MCP_OAUTH_CALLBACK_PATH}")
    );

    let from_disk =
        resolve_phone_oauth_redirect(None, None, Some(0), || Some(45680)).expect("disk port");
    assert_eq!(
        from_disk.uri,
        format!("http://127.0.0.1:45680{MCP_OAUTH_CALLBACK_PATH}")
    );

    // 4. Unbound host with no valid env override returns None (-> 412).
    assert_eq!(
        resolve_phone_oauth_redirect(Some("http://insecure.example/cb"), None, None, || None),
        None
    );
}

#[test]
fn parse_phone_oauth_complete_request_handles_callback_urls_iss_and_rejects_pollution() {
    // Loopback callback URL preserves code, state, and exact RFC 9207 `iss`.
    let cb = parse_phone_oauth_complete_request(PhoneOAuthCompleteRequest {
        callback_url: Some(
            "http://127.0.0.1:45678/api/mcp/oauth/callback?code=code-1&state=st-1&iss=https%3A%2F%2Fauth.notion.so%2F"
                .to_owned(),
        ),
        state: None,
        code: None,
        iss: None,
        error: None,
    })
    .expect("loopback callback url");
    assert_eq!(cb.state.as_deref(), Some("st-1"));
    assert_eq!(cb.code.as_deref(), Some("code-1"));
    assert_eq!(cb.iss.as_deref(), Some("https://auth.notion.so/"));
    assert_eq!(cb.error, None);

    // HTTPS error callback URL is accepted.
    let err_cb = parse_phone_oauth_complete_request(PhoneOAuthCompleteRequest {
        callback_url: Some(
            "https://relay.example.com/cb?state=st-2&error=access_denied".to_owned(),
        ),
        state: None,
        code: None,
        iss: None,
        error: None,
    })
    .expect("https error callback url");
    assert_eq!(err_cb.state.as_deref(), Some("st-2"));
    assert_eq!(err_cb.code, None);
    assert_eq!(err_cb.error.as_deref(), Some("access_denied"));

    // Legacy explicit fields remain backwards-compatible.
    let legacy = parse_phone_oauth_complete_request(PhoneOAuthCompleteRequest {
        callback_url: None,
        state: Some(" st-3 ".to_owned()),
        code: Some(" code-3 ".to_owned()),
        iss: Some("https://issuer.example".to_owned()),
        error: None,
    })
    .expect("legacy fields");
    assert_eq!(legacy.state.as_deref(), Some("st-3"));
    assert_eq!(legacy.code.as_deref(), Some("code-3"));
    assert_eq!(legacy.iss.as_deref(), Some("https://issuer.example"));

    // Reject unsafe, polluted, incomplete, or ambiguous inputs.
    for bad_url in [
        "http://evil.example/api/mcp/oauth/callback?state=s&code=c",
        "https://pen.local/api/mcp/oauth/callback?state=s&code=c",
        "https://user:pass@relay.example.com/cb?state=s&code=c",
        "javascript:alert(1)?state=s&code=c",
        "http://127.0.0.1:45678/cb?state=a&state=b&code=c",
        "http://127.0.0.1:45678/cb?state=a&code=c1&code=c2",
        "http://127.0.0.1:45678/cb?state=a&code=c&iss=i1&iss=i2",
        "http://127.0.0.1:45678/cb?state=a",
        "http://127.0.0.1:45678/cb?code=c",
        "http://127.0.0.1:45678/cb?state=a&code=c\r\n",
        "http://127.0.0.1:45678/cb?state=a\r\n&code=c",
    ] {
        assert!(
            parse_phone_oauth_complete_request(PhoneOAuthCompleteRequest {
                callback_url: Some(bad_url.to_owned()),
                state: None,
                code: None,
                iss: None,
                error: None,
            })
            .is_err(),
            "expected callbackUrl {bad_url:?} to be rejected"
        );
    }

    // Mixing callbackUrl and explicit fields is rejected.
    assert!(
        parse_phone_oauth_complete_request(PhoneOAuthCompleteRequest {
            callback_url: Some("http://127.0.0.1:45678/cb?state=s&code=c".to_owned()),
            state: Some("s".to_owned()),
            code: None,
            iss: None,
            error: None,
        })
        .is_err()
    );
}

#[tokio::test]
async fn phone_oauth_e2e_simulator_loopback_and_real_phone_paste_callback() {
    let (host, oauth, dir) = test_host();

    // Spawn the host's loopback OAuth callback router (same path as production host).
    let callback_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let callback_port = callback_listener.local_addr().unwrap().port();
    let callback_router = crate::mcp_oauth_http::router(
        oauth.clone(),
        host.ui_token(),
        HttpGuard::new(HttpGuardConfig::base(Some(callback_port), false)),
        None,
    );
    tokio::spawn(async move {
        let _ = axum::serve(callback_listener, callback_router).await;
    });

    // Spawn the paired-phone connectors router wired with `callback_port`.
    let phone_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let phone_addr = phone_listener.local_addr().unwrap();
    let phone_app =
        phone_router_with_bound_port(host.clone(), dir.path().to_path_buf(), Some(callback_port));
    tokio::spawn(async move {
        let _ = axum::serve(phone_listener, phone_app).await;
    });

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // 1. Simulator / dev host flow (exercising #6717 native scheme return end-to-end):
    let login_resp = client
        .post(format!("http://{phone_addr}{CONNECTORS_OAUTH_LOGIN_PATH}"))
        .json(&json!({
            "server": "notion",
            "returnToMobileApp": true,
            "mobileScheme": "goat2-native-dev",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::OK);
    assert_eq!(login_resp.headers()["cache-control"], "no-store");
    assert!(
        login_resp
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );
    let login_body: serde_json::Value = login_resp.json().await.unwrap();
    assert_eq!(login_body["server"], "notion");
    assert_eq!(login_body["callbackMode"], "loopback");
    assert_eq!(login_body["pasteCallbackSupported"], true);
    let auth_url = login_body["authorizationUrl"].as_str().unwrap();
    let parsed_auth = url::Url::parse(auth_url).unwrap();
    let redirect_uri = parsed_auth
        .query_pairs()
        .find(|(k, _)| k == "redirect_uri")
        .map(|(_, v)| v.into_owned())
        .unwrap();
    assert_eq!(
        redirect_uri,
        format!("http://127.0.0.1:{callback_port}{MCP_OAUTH_CALLBACK_PATH}")
    );

    // Provider redirects simulator browser to host loopback callback -> 302 to native scheme.
    let cb_resp = client
        .get(format!(
            "{redirect_uri}?state=state-6778-live-canary&code=code-sim-canary"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(cb_resp.status(), StatusCode::FOUND);
    assert_eq!(cb_resp.headers()["cache-control"], "no-store");
    assert_eq!(cb_resp.headers()["pragma"], "no-cache");
    assert_eq!(cb_resp.headers()["x-content-type-options"], "nosniff");
    assert_eq!(cb_resp.headers()["referrer-policy"], "no-referrer");
    let location = cb_resp.headers()["location"].to_str().unwrap();
    assert_eq!(
        location,
        "goat2-native-dev://oauth/connector-callback?state=state-6778-live-canary&result=ok"
    );
    assert!(
        !location.contains("code-sim-canary"),
        "deep-link return must never carry authorization codes"
    );

    // 2. Real phone paste-callback flow (with RFC 9207 `iss` preserved & scheme cleaned up):
    let login_resp2 = client
        .post(format!("http://{phone_addr}{CONNECTORS_OAUTH_LOGIN_PATH}"))
        .json(&json!({
            "server": "notion",
            "returnToMobileApp": true,
            "mobileScheme": "goat2-native",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_resp2.status(), StatusCode::OK);
    assert!(
        oauth
            .mobile_schemes
            .lock()
            .unwrap()
            .contains_key("state-6778-live-canary")
    );

    let complete_resp = client
        .post(format!("http://{phone_addr}{CONNECTORS_OAUTH_COMPLETE_PATH}"))
        .json(&json!({
            "callbackUrl": format!(
                "http://127.0.0.1:{callback_port}{MCP_OAUTH_CALLBACK_PATH}?code=code-phone-canary&state=state-6778-live-canary&iss=https%3A%2F%2Fauth.notion.so"
            ),
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(complete_resp.status(), StatusCode::OK);
    assert_eq!(complete_resp.headers()["cache-control"], "no-store");
    let complete_body: serde_json::Value = complete_resp.json().await.unwrap();
    assert_eq!(complete_body["server"], "notion");
    assert_eq!(complete_body["connected"], true);
    let last_cb = oauth.callbacks.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last_cb.code.as_deref(), Some("code-phone-canary"));
    assert_eq!(last_cb.iss.as_deref(), Some("https://auth.notion.so"));
    assert!(
        !oauth
            .mobile_schemes
            .lock()
            .unwrap()
            .contains_key("state-6778-live-canary"),
        "paste-callback completion must clear pending mobile return scheme"
    );

    // 3. Malformed callbackUrl error must never echo secret code/state back.
    let bad_resp = client
        .post(format!("http://{phone_addr}{CONNECTORS_OAUTH_COMPLETE_PATH}"))
        .json(&json!({
            "callbackUrl": "http://evil.example/cb?code=SECRET_CODE_CANARY&state=SECRET_STATE_CANARY"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(bad_resp.headers()["cache-control"], "no-store");
    let bad_text = bad_resp.text().await.unwrap();
    assert!(!bad_text.contains("SECRET_CODE_CANARY"));
    assert!(!bad_text.contains("SECRET_STATE_CANARY"));
}

#[tokio::test]
async fn phone_oauth_login_unbound_host_returns_user_friendly_412_without_env_var_leak() {
    let (host, _oauth, dir) = test_host();
    let phone_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let phone_addr = phone_listener.local_addr().unwrap();
    let phone_app = phone_router_with_bound_port(host, dir.path().to_path_buf(), None);
    tokio::spawn(async move {
        let _ = axum::serve(phone_listener, phone_app).await;
    });

    let resp = reqwest::Client::new()
        .post(format!("http://{phone_addr}{CONNECTORS_OAUTH_LOGIN_PATH}"))
        .json(&json!({
            "server": "notion",
            "returnToMobileApp": true,
            "mobileScheme": "goat2-native",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(resp.headers()["cache-control"], "no-store");
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["code"], "mobile_oauth_redirect_unconfigured");
    let msg = body["message"].as_str().unwrap();
    assert!(
        !msg.contains("GOAT2_MCP_OAUTH_MOBILE_REDIRECT_URI"),
        "412 user-facing message must not leak internal env var name: {msg}"
    );
    assert!(
        msg.contains("GOAT Desktop"),
        "412 message should guide user to GOAT Desktop: {msg}"
    );
}
