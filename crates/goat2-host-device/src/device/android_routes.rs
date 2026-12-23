//! Authenticated, rate-limited wireless ADB operations.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header::ORIGIN};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::android_adb;
use super::proxy::{
    ProxyState, attach_no_store, attach_origin_cors, device_error_response, is_bearer_authorized,
    json_ok, unauthorized_response,
};

#[derive(Clone)]
pub(crate) struct AdbRateLimiter {
    requests: Arc<StdMutex<VecDeque<Instant>>>,
    max_requests: usize,
    window: Duration,
}

impl AdbRateLimiter {
    pub(crate) fn new(max_requests: usize, window: Duration) -> Self {
        Self {
            requests: Arc::new(StdMutex::new(VecDeque::new())),
            max_requests,
            window,
        }
    }

    pub(crate) fn check_and_record(&self) -> bool {
        let mut requests = self.requests.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        while requests
            .front()
            .is_some_and(|t| now.duration_since(*t) >= self.window)
        {
            requests.pop_front();
        }
        if requests.len() >= self.max_requests {
            return false;
        }
        requests.push_back(now);
        true
    }
}
impl Default for AdbRateLimiter {
    fn default() -> Self {
        Self::new(12, Duration::from_secs(60))
    }
}

type IdentityFuture = std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send>>;

/// Reads the hardware serial (`ro.serialno`) behind an adb serial when the operator grants control,
/// so a later revoke can tell this phone's other transports from different phones. Real adb by
/// default; tests substitute a fixed table.
#[derive(Clone)]
pub(crate) struct AndroidIdentityLookup(Arc<dyn Fn(String) -> IdentityFuture + Send + Sync>);

impl AndroidIdentityLookup {
    #[cfg(test)]
    pub(crate) fn fixed(table: &[(&str, &str)]) -> Self {
        let table: std::collections::HashMap<String, String> = table
            .iter()
            .map(|(serial, hw)| ((*serial).to_owned(), (*hw).to_owned()))
            .collect();
        Self(Arc::new(move |serial| {
            let hw = table.get(&serial).cloned();
            Box::pin(async move { hw })
        }))
    }

    /// A lookup that answers only after `release` is notified, and notifies `started` first.
    #[cfg(test)]
    pub(crate) fn gated(
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    ) -> Self {
        Self(Arc::new(move |_serial| {
            let started = started.clone();
            let release = release.clone();
            Box::pin(async move {
                let released = release.notified();
                started.notify_one();
                released.await;
                None
            })
        }))
    }

    async fn hardware_serial(&self, serial: &str) -> Option<String> {
        (self.0)(serial.to_owned()).await
    }
}

impl Default for AndroidIdentityLookup {
    fn default() -> Self {
        Self(Arc::new(|serial| {
            Box::pin(async move { android_adb::hardware_serial(&serial).await })
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AdbPairRequest {
    address: String,
    pairing_code: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AdbAddressRequest {
    address: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AndroidResumeRequest {
    serial: String,
    #[serde(default)]
    host_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AndroidControlModeRequest {
    serial: String,
    allow_control: bool,
    #[serde(default)]
    host_id: Option<String>,
}

fn error(
    state: &ProxyState,
    headers: &HeaderMap,
    status: StatusCode,
    code: &str,
    message: &str,
) -> Response {
    let mut response = (
        status,
        Json(json!({"ok": false, "code": code, "message": message})),
    )
        .into_response();
    attach_no_store(response.headers_mut());
    attach_origin_cors(&state.http_guard, headers, &mut response);
    response
}
fn guard(state: &ProxyState, headers: &HeaderMap) -> Result<(), Box<Response>> {
    if !is_bearer_authorized(&state.service, headers) {
        return Err(Box::new(unauthorized_response(&state.http_guard, headers)));
    }
    if headers.contains_key(ORIGIN) && state.http_guard.allowed_origin_header(headers).is_none() {
        return Err(Box::new(error(
            state,
            headers,
            StatusCode::FORBIDDEN,
            "forbidden_origin",
            "Forbidden origin",
        )));
    }
    if !state.adb_rate_limiter.check_and_record() {
        return Err(Box::new(error(
            state,
            headers,
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "Too many ADB pairing or connection requests. Try again shortly.",
        )));
    }
    Ok(())
}
fn parse<T: serde::de::DeserializeOwned>(
    state: &ProxyState,
    headers: &HeaderMap,
    body: &Bytes,
    message: &'static str,
) -> Result<T, Box<Response>> {
    serde_json::from_slice(body).map_err(|_| {
        Box::new(error(
            state,
            headers,
            StatusCode::BAD_REQUEST,
            "invalid_input",
            message,
        ))
    })
}

pub(crate) async fn post_adb_pair(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = guard(&state, &headers) {
        return *response;
    }
    let req: AdbPairRequest =
        match parse(&state, &headers, &body, "Invalid ADB pair request payload.") {
            Ok(req) => req,
            Err(response) => return *response,
        };
    if let Err(err) = android_adb::validate_adb_address(&req.address)
        .and_then(|_| android_adb::validate_pairing_code(&req.pairing_code))
    {
        return device_error_response(&state.http_guard, &headers, err);
    }
    match android_adb::adb_pair(&req.address, &req.pairing_code).await {
        Ok(res) => json_ok(
            &state.http_guard,
            &headers,
            json!({"ok": true, "address": res.address, "hint": res.hint}),
        ),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

pub(crate) async fn post_adb_connect(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = guard(&state, &headers) {
        return *response;
    }
    let req: AdbAddressRequest = match parse(
        &state,
        &headers,
        &body,
        "Invalid ADB connect request payload.",
    ) {
        Ok(req) => req,
        Err(response) => return *response,
    };
    if let Err(err) = android_adb::validate_adb_address(&req.address) {
        return device_error_response(&state.http_guard, &headers, err);
    }
    match android_adb::adb_connect(&req.address).await {
        Ok(res) => {
            let _ = state.service.list(false, None).await;
            json_ok(
                &state.http_guard,
                &headers,
                json!({"ok": true, "address": res.address, "duplicateTransport": res.duplicate_transport}),
            )
        }
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

pub(crate) async fn post_adb_disconnect(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = guard(&state, &headers) {
        return *response;
    }
    let req: AdbAddressRequest = match parse(
        &state,
        &headers,
        &body,
        "Invalid ADB disconnect request payload.",
    ) {
        Ok(req) => req,
        Err(response) => return *response,
    };
    let address = match android_adb::validate_adb_disconnect_target(&req.address) {
        Ok(address) => address,
        Err(err) => return device_error_response(&state.http_guard, &headers, err),
    };
    // A phone that leaves adb loses its control grant, and so does every grant not proven to be a
    // different phone, before the transport goes away; a later reconnect starts read-only.
    state
        .service
        .revoke_physical_android_control(None, &address)
        .await;
    // Disconnecting drops the transport, so put the phone's screen settings back while adb can
    // still reach it.
    state
        .service
        .android_keep_awake()
        .restore_now(&address)
        .await;
    match android_adb::adb_disconnect(&address).await {
        Ok(()) => {
            let _ = state.service.list(false, None).await;
            json_ok(
                &state.http_guard,
                &headers,
                json!({"ok": true, "address": address}),
            )
        }
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

/// `POST /api/device/android/resume`: operator-only (UI bearer) resume of a physical Android
/// device halted by emergency stop. Not rate-limited with the pairing routes.
pub(crate) async fn post_android_resume(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    if headers.contains_key(ORIGIN) && state.http_guard.allowed_origin_header(&headers).is_none() {
        return error(
            &state,
            &headers,
            StatusCode::FORBIDDEN,
            "forbidden_origin",
            "Forbidden origin",
        );
    }
    let req: AndroidResumeRequest = match parse(
        &state,
        &headers,
        &body,
        "Invalid Android resume request payload.",
    ) {
        Ok(req) => req,
        Err(response) => return *response,
    };
    if !android_adb::valid_serial(&req.serial) {
        return error(
            &state,
            &headers,
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Invalid Android serial.",
        );
    }
    match state
        .service
        .resume_physical_android(req.host_id.as_deref(), &req.serial)
        .await
    {
        Ok(_) => json_ok(
            &state.http_guard,
            &headers,
            json!({"ok": true, "serial": req.serial}),
        ),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

/// `POST /api/device/android/control-mode`: operator-only (UI bearer) grant or revoke of agent
/// control for one physical Android phone. Agent tokens are refused like any other wrong token.
/// Unknown serials answer 404, emulators 400. A grant records the phone's hardware serial; a revoke
/// also revokes every grant not proven to be a different phone and ends any agent control lease
/// before answering.
pub(crate) async fn post_android_control_mode(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    if headers.contains_key(ORIGIN) && state.http_guard.allowed_origin_header(&headers).is_none() {
        return error(
            &state,
            &headers,
            StatusCode::FORBIDDEN,
            "forbidden_origin",
            "Forbidden origin",
        );
    }
    let req: AndroidControlModeRequest = match parse(
        &state,
        &headers,
        &body,
        "Invalid Android control mode request payload.",
    ) {
        Ok(req) => req,
        Err(response) => return *response,
    };
    if !android_adb::valid_serial(&req.serial) {
        return error(
            &state,
            &headers,
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Invalid Android serial.",
        );
    }
    let host_id = req.host_id.as_deref();
    // Read before the identity lookup: a revoke that lands while adb answers makes this grant stale.
    let generation = state.service.android_control_generation();
    // A companion phone is in no adb, so adb is not asked about it.
    let hardware_serial = if req.allow_control && !super::is_companion_phone(&req.serial) {
        state.android_identity.hardware_serial(&req.serial).await
    } else {
        None
    };
    if let Err(err) = state
        .service
        .set_physical_android_control(
            host_id,
            &req.serial,
            req.allow_control,
            hardware_serial,
            generation,
        )
        .await
    {
        if err.reason == "control_changed" {
            return error(
                &state,
                &headers,
                StatusCode::CONFLICT,
                &err.reason,
                &err.message,
            );
        }
        if err.code == "permission_denied" {
            return error(
                &state,
                &headers,
                StatusCode::FORBIDDEN,
                &err.reason,
                &err.message,
            );
        }
        return device_error_response(&state.http_guard, &headers, err);
    }
    json_ok(
        &state.http_guard,
        &headers,
        json!({"ok": true, "serial": req.serial, "allowControl": req.allow_control}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{
        DeviceService,
        mjpeg::WebRtcPeerRegistry,
        proxy::{MediaTicketStore, router_with_state},
        proxy_tests::{proxy_state, spawn_router},
    };
    use axum::http::header::{ACCESS_CONTROL_ALLOW_ORIGIN, CACHE_CONTROL};

    #[tokio::test]
    async fn routes_enforce_auth_origin_validation_size_and_rate_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = DeviceService::new(tmp.path().to_path_buf(), "test-token".into());
        let mut state = proxy_state(
            &svc,
            &MediaTicketStore::default(),
            &WebRtcPeerRegistry::new(),
        );
        state.adb_rate_limiter = AdbRateLimiter::new(2, Duration::from_secs(60));
        let (addr, server) = spawn_router(router_with_state(state)).await;
        let client = reqwest::Client::new();
        let base = format!("http://{addr}/api/device/adb");
        for path in ["pair", "connect", "disconnect"] {
            for token in [None, Some("wrong")] {
                let mut request = client.post(format!("{base}/{path}")).body("{}");
                if let Some(token) = token {
                    request = request.bearer_auth(token);
                }
                let response = request.send().await.unwrap();
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
                assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
            }
            let response = client
                .post(format!("{base}/{path}"))
                .bearer_auth("test-token")
                .header(ORIGIN, "https://evil.example")
                .body("{}")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
            let response = client
                .request(reqwest::Method::OPTIONS, format!("{base}/{path}"))
                .header(ORIGIN, "goat2://app")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
            assert_eq!(
                response.headers()[ACCESS_CONTROL_ALLOW_ORIGIN],
                "goat2://app"
            );
            let response = client
                .request(reqwest::Method::OPTIONS, format!("{base}/{path}"))
                .header(ORIGIN, "https://evil.example")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        let response = client
            .post(format!("{base}/pair"))
            .bearer_auth("test-token")
            .body("x".repeat(4097))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        for i in 0..3 {
            let response = client
                .post(format!("{base}/connect"))
                .bearer_auth("test-token")
                .header(ORIGIN, "goat2://app")
                .body(r#"{"address":"-flag:5555"}"#)
                .send()
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if i == 2 {
                    StatusCode::TOO_MANY_REQUESTS
                } else {
                    StatusCode::BAD_REQUEST
                }
            );
            assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
            assert_eq!(
                response.headers()[ACCESS_CONTROL_ALLOW_ORIGIN],
                "goat2://app"
            );
        }
        server.abort();
    }

    #[tokio::test]
    async fn invalid_inputs_never_echo_pairing_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = DeviceService::new(tmp.path().to_path_buf(), "test-token".into());
        let state = proxy_state(
            &svc,
            &MediaTicketStore::default(),
            &WebRtcPeerRegistry::new(),
        );
        let (addr, server) = spawn_router(router_with_state(state)).await;
        let client = reqwest::Client::new();
        for (path, body) in [
            ("connect", r#"{"address":"127.0.0.1:0"}"#),
            ("disconnect", r#"{"address":"bad;cmd:5555"}"#),
            ("disconnect", r#"{"address":"-bad._adb-tls-connect._tcp"}"#),
            (
                "disconnect",
                r#"{"address":"bad;sh._adb-tls-connect._tcp"}"#,
            ),
            ("disconnect", r#"{"address":"a..b._adb-tls-connect._tcp"}"#),
            (
                "pair",
                r#"{"address":"localhost:5555","pairingCode":"abc"}"#,
            ),
            ("pair", r#"{"address":"localhost:5555","pairingCode":"12"}"#),
            (
                "pair",
                r#"{"address":"localhost:5555","pairingCode":"987654","#,
            ),
            (
                "pair",
                r#"{"address":"localhost:5555","pairingCode":"987654","extra":true}"#,
            ),
        ] {
            let response = client
                .post(format!("http://{addr}/api/device/adb/{path}"))
                .bearer_auth("test-token")
                .body(body)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
            assert!(!response.text().await.unwrap().contains("987654"));
        }
        server.abort();
    }

    #[tokio::test]
    async fn android_resume_route_is_operator_only_and_clears_emergency_pause() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = DeviceService::new(tmp.path().to_path_buf(), "test-token".into());
        svc.inner
            .lock()
            .unwrap()
            .state
            .devices
            .push(crate::device::DeviceSummary {
                host_id: "local".into(),
                id: "R5CT1".into(),
                platform: crate::device::DevicePlatform::Android,
                name: "Pixel".into(),
                version: "Android 16.0".into(),
                booted: true,
                physical: true,
                transport: Some("usb".into()),
                paused: None,
                allow_control: None,
                locked: None,
                wait_auth: None,
            });
        svc.emergency_stop_physical_sessions().await;
        let state = proxy_state(
            &svc,
            &MediaTicketStore::default(),
            &WebRtcPeerRegistry::new(),
        );
        let (addr, server) = spawn_router(router_with_state(state)).await;
        let client = reqwest::Client::new();
        let url = format!("http://{addr}/api/device/android/resume");
        let body = r#"{"serial":"R5CT1"}"#;
        for token in [None, Some("wrong")] {
            let mut request = client.post(&url).body(body);
            if let Some(token) = token {
                request = request.bearer_auth(token);
            }
            assert_eq!(
                request.send().await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
        }
        let bad = client
            .post(&url)
            .bearer_auth("test-token")
            .body(r#"{"serial":"a b;rm"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
        let unknown = client
            .post(&url)
            .bearer_auth("test-token")
            .body(r#"{"serial":"NOPE1"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        assert_eq!(svc.state().await.devices[0].paused, Some(true));
        let ok = client
            .post(&url)
            .bearer_auth("test-token")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(svc.state().await.devices[0].paused, None);
        server.abort();
    }

    #[tokio::test]
    async fn android_control_mode_route_is_operator_only_and_validates_the_device() {
        use crate::device::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
        let fake = FakeDeviceHost::with_android(vec![
            FakeHubDevice::android("R5CT1", "Pixel").booted().physical(),
            FakeHubDevice::android("192.168.0.7:5555", "Pixel")
                .booted()
                .physical(),
            FakeHubDevice::android("emulator-5554", "goat-dev").booted(),
        ]);
        let tmp = tempfile::tempdir().unwrap();
        // A person's grant is the subject here: start without the USB default (plan 2026-12-09 S12).
        crate::device::test_support::usb_control_default_off(tmp.path());
        let svc = DeviceService::with_host(tmp.path().to_path_buf(), "test-token".into(), fake);
        enable_device_support(&svc, true).await;
        let agent_token = svc.issue_physical_ios_agent_token(None).unwrap();
        let mut state = proxy_state(
            &svc,
            &MediaTicketStore::default(),
            &WebRtcPeerRegistry::new(),
        );
        // adb can read the USB transport's hardware serial but not the Wi-Fi one.
        state.android_identity = AndroidIdentityLookup::fixed(&[("R5CT1", "HW-1")]);
        let (addr, server) = spawn_router(router_with_state(state)).await;
        let client = reqwest::Client::new();
        let url = format!("http://{addr}/api/device/android/control-mode");
        let grant = r#"{"serial":"R5CT1","allowControl":true}"#;
        let allow = |svc: &Arc<DeviceService>| {
            let svc = svc.clone();
            async move {
                svc.state()
                    .await
                    .devices
                    .into_iter()
                    .find(|d| d.id == "R5CT1")
                    .and_then(|d| d.allow_control)
            }
        };
        assert_eq!(allow(&svc).await, Some(false));

        // No token, a wrong token and an agent token are all refused; nothing is granted.
        for token in [None, Some("wrong"), Some(agent_token.as_str())] {
            let mut request = client.post(&url).body(grant);
            if let Some(token) = token {
                request = request.bearer_auth(token);
            }
            let response = request.send().await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
        }
        let forbidden = client
            .post(&url)
            .bearer_auth("test-token")
            .header(ORIGIN, "https://evil.example")
            .body(grant)
            .send()
            .await
            .unwrap();
        assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
        assert_eq!(allow(&svc).await, Some(false));

        for (body, status) in [
            (
                r#"{"serial":"a b;rm","allowControl":true}"#,
                StatusCode::BAD_REQUEST,
            ),
            (r#"{"serial":"R5CT1"}"#, StatusCode::BAD_REQUEST),
            (
                r#"{"serial":"R5CT1","allowControl":true,"extra":1}"#,
                StatusCode::BAD_REQUEST,
            ),
            (
                r#"{"serial":"emulator-5554","allowControl":true}"#,
                StatusCode::BAD_REQUEST,
            ),
            (
                r#"{"serial":"NOPE1","allowControl":true}"#,
                StatusCode::NOT_FOUND,
            ),
            (
                r#"{"serial":"R5CT1","allowControl":true,"hostId":"remote-a"}"#,
                StatusCode::SERVICE_UNAVAILABLE,
            ),
        ] {
            let response = client
                .post(&url)
                .bearer_auth("test-token")
                .body(body)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), status, "{body}");
            assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
        }
        assert_eq!(allow(&svc).await, Some(false));

        let preflight = client
            .request(reqwest::Method::OPTIONS, &url)
            .header(ORIGIN, "goat2://app")
            .send()
            .await
            .unwrap();
        assert_eq!(preflight.status(), StatusCode::NO_CONTENT);

        let ok = client
            .post(&url)
            .bearer_auth("test-token")
            .header(ORIGIN, "goat2://app")
            .body(grant)
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(ok.headers()[ACCESS_CONTROL_ALLOW_ORIGIN], "goat2://app");
        let body: serde_json::Value = ok.json().await.unwrap();
        assert_eq!(
            body,
            json!({"ok": true, "serial": "R5CT1", "allowControl": true})
        );
        assert_eq!(allow(&svc).await, Some(true));

        // The Wi-Fi transport is granted too; its identity is unknown, so revoking USB revokes it.
        let wifi = client
            .post(&url)
            .bearer_auth("test-token")
            .body(r#"{"serial":"192.168.0.7:5555","allowControl":true}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(wifi.status(), StatusCode::OK);
        let revoke = client
            .post(&url)
            .bearer_auth("test-token")
            .body(r#"{"serial":"R5CT1","allowControl":false,"hostId":"local"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(revoke.status(), StatusCode::OK);
        assert_eq!(allow(&svc).await, Some(false));
        let wifi_allow = svc
            .state()
            .await
            .devices
            .into_iter()
            .find(|d| d.id == "192.168.0.7:5555")
            .and_then(|d| d.allow_control);
        assert_eq!(wifi_allow, Some(false));

        // Device support off: the route answers 403 and grants nothing.
        svc.configure(crate::device::DeviceConfigureInput {
            enabled: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        let off = client
            .post(&url)
            .bearer_auth("test-token")
            .body(grant)
            .send()
            .await
            .unwrap();
        assert_eq!(off.status(), StatusCode::FORBIDDEN);
        let body: serde_json::Value = off.json().await.unwrap();
        assert_eq!(body["code"], "device_support_disabled");
        assert!(!svc.has_physical_android_control_grants(None));
        server.abort();
        svc.shutdown_all().await;
    }

    #[tokio::test]
    async fn a_revoke_during_a_pending_grant_wins() {
        use crate::device::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
        let fake = FakeDeviceHost::with_android(vec![
            FakeHubDevice::android("R5CT1", "Pixel").booted().physical(),
            FakeHubDevice::android("192.168.0.7:5555", "Pixel")
                .booted()
                .physical(),
        ]);
        let tmp = tempfile::tempdir().unwrap();
        let svc = DeviceService::with_host(tmp.path().to_path_buf(), "test-token".into(), fake);
        enable_device_support(&svc, true).await;
        svc.set_physical_android_control(
            None,
            "R5CT1",
            true,
            None,
            svc.android_control_generation(),
        )
        .await
        .unwrap();
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let mut state = proxy_state(
            &svc,
            &MediaTicketStore::default(),
            &WebRtcPeerRegistry::new(),
        );
        state.android_identity = AndroidIdentityLookup::gated(started.clone(), release.clone());
        let (addr, server) = spawn_router(router_with_state(state)).await;
        let client = reqwest::Client::new();
        let url = format!("http://{addr}/api/device/android/control-mode");

        // Enabling the Wi-Fi row blocks in the identity lookup.
        let pending = tokio::spawn({
            let client = client.clone();
            let url = url.clone();
            async move {
                client
                    .post(&url)
                    .bearer_auth("test-token")
                    .body(r#"{"serial":"192.168.0.7:5555","allowControl":true}"#)
                    .send()
                    .await
                    .unwrap()
            }
        });
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .expect("grant reached the identity lookup");
        // Meanwhile the operator turns USB control off; the revoke answers first.
        let revoke = client
            .post(&url)
            .bearer_auth("test-token")
            .body(r#"{"serial":"R5CT1","allowControl":false}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(revoke.status(), StatusCode::OK);
        release.notify_one();
        let late = tokio::time::timeout(Duration::from_secs(10), pending)
            .await
            .expect("pending grant answered")
            .unwrap();
        assert_eq!(late.status(), StatusCode::CONFLICT);
        let body: serde_json::Value = late.json().await.unwrap();
        assert_eq!(body["code"], "control_changed");
        let devices = svc.state().await.devices;
        for id in ["R5CT1", "192.168.0.7:5555"] {
            let row = devices.iter().find(|d| d.id == id).unwrap();
            assert_eq!(row.allow_control, Some(false), "{id}");
        }
        assert!(!svc.has_physical_android_control_grants(None));
        server.abort();
        svc.shutdown_all().await;
    }

    #[tokio::test]
    async fn a_reconnect_during_a_pending_grant_starts_read_only() {
        use crate::device::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
        let phone = || FakeHubDevice::android("R5CT1", "Pixel").booted().physical();
        let fake = FakeDeviceHost::with_android(vec![phone()]);
        let tmp = tempfile::tempdir().unwrap();
        crate::device::test_support::usb_control_default_off(tmp.path());
        let svc =
            DeviceService::with_host(tmp.path().to_path_buf(), "test-token".into(), fake.clone());
        enable_device_support(&svc, true).await;
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let mut state = proxy_state(
            &svc,
            &MediaTicketStore::default(),
            &WebRtcPeerRegistry::new(),
        );
        state.android_identity = AndroidIdentityLookup::gated(started.clone(), release.clone());
        let (addr, server) = spawn_router(router_with_state(state)).await;
        let url = format!("http://{addr}/api/device/android/control-mode");
        let pending = tokio::spawn(async move {
            reqwest::Client::new()
                .post(&url)
                .bearer_auth("test-token")
                .body(r#"{"serial":"R5CT1","allowControl":true}"#)
                .send()
                .await
                .unwrap()
        });
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .expect("grant reached the identity lookup");
        // The phone drops out of adb and comes back while the grant waits.
        assert!(fake.hub().remove_device("R5CT1"));
        svc.list(false, None).await.unwrap();
        fake.hub().add_device(phone());
        svc.list(false, None).await.unwrap();
        release.notify_one();
        let late = tokio::time::timeout(Duration::from_secs(10), pending)
            .await
            .expect("pending grant answered")
            .unwrap();
        assert_eq!(late.status(), StatusCode::CONFLICT);
        let row = svc
            .state()
            .await
            .devices
            .into_iter()
            .find(|d| d.id == "R5CT1")
            .unwrap();
        assert_eq!(row.allow_control, Some(false));
        server.abort();
        svc.shutdown_all().await;
    }

    #[cfg(feature = "native-rust-ios")]
    #[tokio::test]
    async fn turning_a_companion_phone_on_asks_adb_nothing() {
        use crate::device::test_support::{FakeDeviceHost, enable_device_support};

        let tmp = tempfile::tempdir().unwrap();
        let svc = DeviceService::with_host(
            tmp.path().to_path_buf(),
            "test-token".into(),
            FakeDeviceHost::with_android(Vec::new()),
        );
        enable_device_support(&svc, true).await;
        let invite = svc.pair_android_bridge(Some("ws://127.0.0.1:1")).unwrap();
        let mut state = proxy_state(
            &svc,
            &MediaTicketStore::default(),
            &WebRtcPeerRegistry::new(),
        );
        // An identity lookup would wait here until it is released, which never happens.
        state.android_identity = AndroidIdentityLookup::gated(Arc::default(), Arc::default());
        let (addr, server) = spawn_router(router_with_state(state)).await;
        let grant = reqwest::Client::new()
            .post(format!("http://{addr}/api/device/android/control-mode"))
            .bearer_auth("test-token")
            .body(json!({ "serial": invite.device_id, "allowControl": true }).to_string())
            .send();
        let granted = tokio::time::timeout(Duration::from_secs(10), grant)
            .await
            .expect("adb was asked about a companion phone")
            .unwrap();
        assert_eq!(granted.status(), StatusCode::OK);
        server.abort();
    }
}
