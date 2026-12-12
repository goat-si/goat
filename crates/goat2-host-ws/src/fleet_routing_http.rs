//! Local-UI HTTP routes for fleet runtime routing status and Tailscale/CLI-proxy settings
//! (`#264` / Lane B2).
//!
//! Security & Architecture Invariants:
//! - Mounted behind `http_guard::middleware` (`Host`, `Origin`, `Sec-Fetch-Site`) AND Bearer
//!   `ui_token` verification before any body read.
//! - Managed relays ALWAYS report `allowProxy: false`.
//! - OpenCodex is primary (`tier: "primary"`, `envIsolated: true`) and NEVER receives CLI proxy
//!   environment variables (`OPENAI_BASE_URL`, `ANTHROPIC_BASE_URL`, `HTTP(S)_PROXY`).
//! - `cliProxyEndpoint` is strictly validated fail-closed: `http`/`https` only, no userinfo/query/
//!   fragment/control chars, `<= 256` chars, and host MUST be loopback (`127.0.0.1`, `::1`, exact
//!   `localhost`) OR Tailscale (`100.64.0.0/10` or valid `*.ts.net`). Tailscale endpoints require
//!   `tailscaleProxyRouting == true && tailscale.state == "running"` and fail closed with
//!   `routeClass: "blocked_tailnet_down"` when the tailnet is down — never falling back to relay.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use goat2_fleet::naming::{TailscaleRead, read_tailscale};
pub use goat2_host_kit::fleet_routing::{
    CliProxyEndpointError, CliProxyRuntimeStatus, DEFAULT_MANAGED_RELAY_ENDPOINT, EndpointHostKind,
    FleetRuntimeStatusPayload, ManagedRelayStatus, OpenCodexInputs, OpenCodexRuntimeStatus,
    TailscaleRuntimeStatus, UpdateRoutingSettingsBody, ValidatedCliProxyEndpoint,
    apply_routing_update, build_runtime_status, validate_cli_proxy_endpoint,
};
use goat2_host_kit::settings::SettingsStore;
use serde_json::json;

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::WsHost;
use crate::http_guard::HttpGuard;

const MAX_BODY_BYTES: usize = 64 * 1024;

/// Injectable Tailscale probe so production calls `goat2_fleet::naming::read_tailscale()` on a
/// blocking thread while tests inject deterministic snapshots.
pub trait TailscaleProbe: Send + Sync + 'static {
    fn read(&self) -> TailscaleRead;
}

struct SystemTailscaleProbe;

impl TailscaleProbe for SystemTailscaleProbe {
    fn read(&self) -> TailscaleRead {
        read_tailscale()
    }
}

#[derive(Clone)]
struct FleetRoutingState {
    host: Arc<dyn WsHost>,
    settings: Arc<SettingsStore>,
    probe: Arc<dyn TailscaleProbe>,
    ui_token: String,
    http_guard: HttpGuard,
}

/// Mount `GET /api/fleet/runtime-status` and `POST /api/fleet/routing-settings`.
pub fn router(
    host: Arc<dyn WsHost>,
    settings: Arc<SettingsStore>,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    router_with_probe(
        host,
        settings,
        Arc::new(SystemTailscaleProbe),
        ui_token,
        http_guard,
    )
}

pub fn router_with_probe(
    host: Arc<dyn WsHost>,
    settings: Arc<SettingsStore>,
    probe: Arc<dyn TailscaleProbe>,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    let state = FleetRoutingState {
        host,
        settings,
        probe,
        ui_token,
        http_guard,
    };
    Router::new()
        .route(
            "/api/fleet/runtime-status",
            get(get_runtime_status).options(preflight_get),
        )
        .route(
            "/api/fleet/routing-settings",
            post(post_routing_settings).options(preflight_post),
        )
        .with_state(state)
}

async fn preflight_get(State(state): State<FleetRoutingState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &state.http_guard,
        &headers,
        "GET, OPTIONS",
        "authorization, content-type",
    )
}

async fn preflight_post(State(state): State<FleetRoutingState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &state.http_guard,
        &headers,
        "POST, OPTIONS",
        "authorization, content-type",
    )
}

/// What the OpenCodex row reads from this host.
pub fn open_codex_inputs(host: &dyn WsHost) -> OpenCodexInputs {
    let providers = host.current_providers();
    OpenCodexInputs {
        providers_known: providers.is_some(),
        has_enabled_codex: providers
            .as_ref()
            .is_some_and(|list| list.iter().any(|p| p.driver == "codex" && p.enabled)),
        follows_home: host
            .auto_update_state()
            .map(|auto| auto.follows_home.is_some()),
    }
}

async fn read_tailscale_async(probe: Arc<dyn TailscaleProbe>) -> TailscaleRead {
    tokio::task::spawn_blocking(move || probe.read())
        .await
        .unwrap_or_else(|_| TailscaleRead::missing())
}

async fn get_runtime_status(
    State(state): State<FleetRoutingState>,
    headers: HeaderMap,
) -> Response {
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        let settings = state.settings.get();
        let tailscale = read_tailscale_async(state.probe.clone()).await;
        let payload = build_runtime_status(
            &open_codex_inputs(state.host.as_ref()),
            &settings,
            &tailscale,
        );
        json_response(StatusCode::OK, payload)
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

async fn post_routing_settings(
    State(state): State<FleetRoutingState>,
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
            Ok(bytes) => match serde_json::from_slice::<UpdateRoutingSettingsBody>(&bytes) {
                Err(_) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
                ),
                Ok(patch) => {
                    let tailscale = read_tailscale_async(state.probe.clone()).await;
                    match apply_routing_update(&state.settings, patch, &tailscale) {
                        Ok(saved) => json_response(
                            StatusCode::OK,
                            build_runtime_status(
                                &open_codex_inputs(state.host.as_ref()),
                                &saved,
                                &tailscale,
                            ),
                        ),
                        Err(err) => json_response(
                            StatusCode::from_u16(err.status).unwrap_or(StatusCode::BAD_REQUEST),
                            json!({ "error": err.error, "message": err.message }),
                        ),
                    }
                }
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::TailscaleState;
    use std::net::SocketAddr;
    use std::sync::Mutex;

    use goat2_contracts::{ThreadCard, ThreadId};
    use goat2_fleet::naming::TailscaleStatusReason;
    use tokio::sync::broadcast;

    struct FixedTailscaleProbe(Mutex<TailscaleRead>);

    impl TailscaleProbe for FixedTailscaleProbe {
        fn read(&self) -> TailscaleRead {
            self.0.lock().unwrap().clone()
        }
    }

    struct StubWsHost;

    #[async_trait::async_trait]
    impl WsHost for StubWsHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
        }

        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }

        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }

        fn ui_token(&self) -> String {
            "tok".to_owned()
        }
        fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
            unimplemented!("not used in routing http tests")
        }
        fn bots(&self) -> Vec<crate::api::BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> broadcast::Receiver<crate::api::CardUpdate> {
            broadcast::channel(1).1
        }
        fn watch_thread(
            &self,
            _thread_id: &ThreadId,
        ) -> (
            broadcast::Receiver<crate::api::ThreadLive>,
            Vec<crate::api::StreamingItem>,
        ) {
            (broadcast::channel(1).1, Vec::new())
        }
        fn live_streams(
            &self,
            _thread_id: &ThreadId,
            _streams: &[u64],
        ) -> std::collections::HashSet<u64> {
            std::collections::HashSet::new()
        }
        fn running_items(&self, _thread_id: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
            Vec::new()
        }
        fn item_is_running(
            &self,
            _thread_id: &ThreadId,
            _item: &Arc<goat2_contracts::TurnItem>,
        ) -> bool {
            false
        }
        async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
            unimplemented!("not used")
        }
        fn serve_card(&self, card: ThreadCard) -> ThreadCard {
            card
        }
    }

    fn running_tailscale() -> TailscaleRead {
        TailscaleRead {
            state: TailscaleState::Running,
            status_reason: TailscaleStatusReason::Running,
            self_ipv4: Some("100.64.10.20".to_owned()),
            magic_dns: Some("mac-studio.tail123.ts.net".to_owned()),
            https_serve_enabled: true,
            user_display_name: Some("Jun".to_owned()),
            peer_host_names: Vec::new(),
            peers: Vec::new(),
        }
    }

    fn stopped_tailscale() -> TailscaleRead {
        TailscaleRead {
            state: TailscaleState::Stopped,
            status_reason: TailscaleStatusReason::NotRunning,
            self_ipv4: None,
            magic_dns: None,
            https_serve_enabled: false,
            user_display_name: None,
            peer_host_names: Vec::new(),
            peers: Vec::new(),
        }
    }

    async fn spawn_guarded_app(
        settings: Arc<SettingsStore>,
        probe: Arc<FixedTailscaleProbe>,
        token: &str,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let guard = HttpGuard::for_server(addr.port());
        let app = router_with_probe(
            Arc::new(StubWsHost),
            settings,
            probe,
            token.to_owned(),
            guard.clone(),
        )
        .layer(axum::middleware::from_fn_with_state(
            guard,
            crate::http_guard::middleware,
        ));
        let handle = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

    fn http_client() -> reqwest::Client {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
    }

    #[test]
    fn cli_proxy_endpoint_validator_blocks_ssrf_and_accepts_loopback_and_tailscale() {
        // Accepted loopback hosts
        for ok in [
            "http://127.0.0.1:8317",
            "https://127.0.0.1:8443/v1",
            "http://localhost:8317",
            "http://[::1]:8317",
        ] {
            let parsed = validate_cli_proxy_endpoint(ok).expect(ok);
            assert_eq!(parsed.host_kind, EndpointHostKind::Loopback, "{ok}");
        }

        // Accepted Tailscale CGNAT and *.ts.net hosts
        for ok in [
            "http://100.64.0.1:8317",
            "https://100.127.255.254:443",
            "https://mac-studio.tail1234.ts.net",
            "http://box.ts.net:8317/proxy",
        ] {
            let parsed = validate_cli_proxy_endpoint(ok).expect(ok);
            assert_eq!(parsed.host_kind, EndpointHostKind::Tailnet, "{ok}");
        }

        // Rejected SSRF / scheme / userinfo / query / fragment / non-CGNAT / length attacks
        let too_long = format!("http://127.0.0.1:8317/{}", "a".repeat(250));
        for bad in [
            "http://169.254.169.254/latest/meta-data",
            "https://evil.example.com",
            "http://10.0.0.1:8317",
            "http://192.168.1.10:8317",
            "http://0.0.0.0:8317",
            "http://127.0.0.2:8317",
            "http://[::ffff:127.0.0.1]:8317",
            "http://[::ffff:169.254.169.254]:8317",
            "http://100.63.255.255:8317",
            "http://100.128.0.0:8317",
            "http://localhost.:8317",
            "http://localhost.evil.com:8317",
            "http://ts.net:8317",
            "http://.ts.net:8317",
            "http://evilts.net:8317",
            "http://evil-ts.net:8317",
            "http://foo.ts.net.evil.com:8317",
            "http://box.ts.net.:8317",
            "http://user:pass@127.0.0.1:8317",
            "http://user@127.0.0.1:8317",
            "http://127.0.0.1:8317?",
            "http://127.0.0.1:8317#",
            "http://127.0.0.1:8317/?key=1",
            "http://127.0.0.1:8317/#frag",
            "ftp://127.0.0.1:21",
            "file:///etc/passwd",
            "http://127.0.0.1:8317/\nInjected: 1",
            too_long.as_str(),
        ] {
            assert!(
                validate_cli_proxy_endpoint(bad).is_err(),
                "expected SSRF/invalid endpoint to be rejected: {bad}"
            );
        }
    }

    #[tokio::test]
    async fn unauth_401_cross_origin_403_and_ssrf_400_are_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(SettingsStore::open(dir.path()));
        let probe = Arc::new(FixedTailscaleProbe(Mutex::new(running_tailscale())));
        let (base, handle) = spawn_guarded_app(settings, probe, "secret-token").await;
        let http = http_client();

        // Unauthenticated GET -> 401
        let resp = http
            .get(format!("{base}/api/fleet/runtime-status"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);

        // Cross-origin Origin -> 403
        let resp = http
            .get(format!("{base}/api/fleet/runtime-status"))
            .header("origin", "https://attacker.invalid")
            .bearer_auth("secret-token")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);

        // SSRF metadata IP -> 400
        let resp = http
            .post(format!("{base}/api/fleet/routing-settings"))
            .bearer_auth("secret-token")
            .header("content-type", "application/json")
            .body(r#"{"cliProxyEnabled":true,"cliProxyEndpoint":"http://169.254.169.254/latest/meta-data"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["error"], "disallowed_host");
        handle.abort();
    }

    #[tokio::test]
    async fn tailnet_endpoint_fails_closed_when_tailscale_drops_and_managed_relay_never_proxies() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(SettingsStore::open(dir.path()));
        let probe = Arc::new(FixedTailscaleProbe(Mutex::new(running_tailscale())));
        let (base, handle) = spawn_guarded_app(settings, probe.clone(), "tok").await;
        let http = http_client();

        // 1. Tailnet endpoint rejected while tailscaleProxyRouting is false.
        let rejected = http
            .post(format!("{base}/api/fleet/routing-settings"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"tailscaleProxyRouting":false,"cliProxyEnabled":true,"cliProxyEndpoint":"http://100.64.10.20:8317"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(rejected.status(), reqwest::StatusCode::BAD_REQUEST);

        // 2. Enabling tailscaleProxyRouting while running activates routeClass = "tailnet".
        let ok = http
            .post(format!("{base}/api/fleet/routing-settings"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"tailscaleProxyRouting":true,"cliProxyEnabled":true,"cliProxyEndpoint":"http://100.64.10.20:8317"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), reqwest::StatusCode::OK);
        let body: serde_json::Value = ok.json().await.unwrap();
        assert_eq!(body["managedRelay"]["allowProxy"], false);
        assert_eq!(body["openCodex"]["tier"], "primary");
        assert_eq!(body["openCodex"]["envIsolated"], true);
        assert_eq!(body["tailscale"]["state"], "running");
        assert_eq!(body["tailscale"]["statusReason"], "running");
        assert_eq!(body["tailscale"]["tailnetIpv4"], "100.64.10.20");
        assert_eq!(
            body["tailscale"]["magicDnsName"],
            "mac-studio.tail123.ts.net"
        );
        assert_eq!(body["tailscale"]["httpsServeEnabled"], true);
        assert_eq!(body["tailscale"]["proxyRoutingEnabled"], true);
        assert_eq!(body["cliProxy"]["tier"], "secondary");
        assert_eq!(body["cliProxy"]["enabled"], true);
        assert_eq!(body["cliProxy"]["configured"], true);
        assert_eq!(body["cliProxy"]["routeClass"], "tailnet");

        // 3. When Tailscale drops, runtime-status fails closed with blocked_tailnet_down (never relay!).
        *probe.0.lock().unwrap() = stopped_tailscale();
        let down = http
            .get(format!("{base}/api/fleet/runtime-status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap();
        assert_eq!(down.status(), reqwest::StatusCode::OK);
        let down_body: serde_json::Value = down.json().await.unwrap();
        assert_eq!(down_body["managedRelay"]["allowProxy"], false);
        assert_eq!(down_body["tailscale"]["state"], "stopped");
        assert_eq!(down_body["tailscale"]["statusReason"], "not_running");
        assert_eq!(down_body["cliProxy"]["routeClass"], "blocked_tailnet_down");
        assert_eq!(down_body["cliProxy"]["healthy"], false);

        // 4. Loopback endpoint still works cleanly even when Tailscale is down.
        let loopback = http
            .post(format!("{base}/api/fleet/routing-settings"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"cliProxyEnabled":true,"cliProxyEndpoint":"http://127.0.0.1:8317"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(loopback.status(), reqwest::StatusCode::OK);
        let lb_body: serde_json::Value = loopback.json().await.unwrap();
        assert_eq!(lb_body["cliProxy"]["routeClass"], "loopback");
        assert_eq!(lb_body["cliProxy"]["endpoint"], "http://127.0.0.1:8317");
        handle.abort();
    }

    #[tokio::test]
    async fn clearing_cli_proxy_endpoint_with_null_resets_saved_value_while_omission_preserves_it()
    {
        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(SettingsStore::open(dir.path()));
        let probe = Arc::new(FixedTailscaleProbe(Mutex::new(running_tailscale())));
        let (base, handle) = spawn_guarded_app(settings, probe, "tok").await;
        let http = http_client();

        // 1. Save a loopback endpoint and verify standalone openCodex role alignment.
        let saved: serde_json::Value = http
            .post(format!("{base}/api/fleet/routing-settings"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"cliProxyEnabled":true,"cliProxyEndpoint":"http://127.0.0.1:8317"}"#)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(saved["openCodex"]["role"], "standalone");
        assert_eq!(saved["openCodex"]["healthy"], false);
        assert_eq!(saved["cliProxy"]["configured"], true);
        assert_eq!(saved["cliProxy"]["endpoint"], "http://127.0.0.1:8317");
        assert_eq!(saved["cliProxy"]["routeClass"], "loopback");

        // 2. Omitting cliProxyEndpoint (`{}`) preserves the previously saved endpoint.
        let preserved: serde_json::Value = http
            .post(format!("{base}/api/fleet/routing-settings"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(preserved["cliProxy"]["configured"], true);
        assert_eq!(preserved["cliProxy"]["endpoint"], "http://127.0.0.1:8317");
        assert_eq!(preserved["cliProxy"]["routeClass"], "loopback");

        // 3. Explicit `"cliProxyEndpoint": null` clears the persisted endpoint (P1-B2-1).
        let cleared: serde_json::Value = http
            .post(format!("{base}/api/fleet/routing-settings"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"cliProxyEnabled":false,"cliProxyEndpoint":null}"#)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(cleared["cliProxy"]["enabled"], false);
        assert_eq!(cleared["cliProxy"]["configured"], false);
        assert!(cleared["cliProxy"]["endpoint"].is_null());
        assert_eq!(cleared["cliProxy"]["routeClass"], "none");

        // 4. Subsequent GET confirms cleared state persisted.
        let after: serde_json::Value = http
            .get(format!("{base}/api/fleet/runtime-status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(after["cliProxy"]["configured"], false);
        assert!(after["cliProxy"]["endpoint"].is_null());
        assert_eq!(after["cliProxy"]["routeClass"], "none");
        handle.abort();
    }
}
