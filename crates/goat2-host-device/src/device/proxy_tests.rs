//! Unit & integration tests for `device::proxy` and `device::mjpeg`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::http::StatusCode;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_ORIGIN, AUTHORIZATION, CACHE_CONTROL, COOKIE, ORIGIN,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message as TungMsg;

use crate::http_guard::{HttpGuard, HttpGuardConfig};

use super::DeviceService;
use super::mjpeg::{
    MAX_PEERS_PER_SESSION, MjpegPartTracker, SIGNAL_MAX_BYTES, WebRtcPeerRegistry,
    repeat_still_frame_channel,
};
use super::proxy::{
    MAX_MEDIA_TICKETS, MediaTicketStore, MintedMediaTicket, ProxyState, router_with_state,
};
use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support, fake_png};

const SIM: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";

pub(super) fn test_guard() -> HttpGuard {
    HttpGuard::new(HttpGuardConfig::base(None, true))
}

pub(super) async fn spawn_router(
    app: Router,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, handle)
}

pub(super) fn proxy_state(
    svc: &Arc<DeviceService>,
    tickets: &MediaTicketStore,
    peers: &WebRtcPeerRegistry,
) -> ProxyState {
    ProxyState {
        serve_emu_idle: Default::default(),
        service: svc.clone(),
        http_guard: test_guard(),
        tickets: tickets.clone(),
        input_tickets: MediaTicketStore::new(crate::physical_ios::INPUT_TICKET_TTL),
        peers: peers.clone(),
        http: super::proxy::build_hub_http_client(),
        ws_ping_interval: super::proxy::DEFAULT_WS_PING_INTERVAL,
        ws_pong_timeout: super::proxy::DEFAULT_WS_PONG_TIMEOUT,
        adb_rate_limiter: Default::default(),
    }
}

pub(super) fn offer_url(base: &str, ticket: &str) -> String {
    format!("{base}/api/device-hub/vendor/serve-sim/helper/{SIM}/webrtc/offer?wsTicket={ticket}")
}

pub(super) async fn post_offer(
    client: &reqwest::Client,
    base: &str,
    ticket: &str,
    session_id: &str,
) -> reqwest::Response {
    client
        .post(offer_url(base, ticket))
        .json(&json!({ "sessionId": session_id }))
        .send()
        .await
        .unwrap()
}

#[test]
fn media_ticket_store_enforces_origin_ttl_and_revocation() {
    let store = MediaTicketStore::new(Duration::from_secs(600));
    let t0 = Instant::now();
    let minted = store.mint_at(Some("goat2://app".to_owned()), t0).unwrap();
    assert_eq!(minted.expires_in_secs, 600);

    // Wrong origin rejected.
    assert!(
        store
            .verify_at(&minted.ticket, Some("http://evil.example"), true, t0)
            .is_none()
    );
    // Missing origin rejected when require_origin is true (POST / WS), allowed for read-only GET <img>.
    assert!(store.verify_at(&minted.ticket, None, true, t0).is_none());
    assert!(store.verify_at(&minted.ticket, None, false, t0).is_some());
    // Matching origin (case-normalized) succeeds and is reusable within TTL.
    let auth1 = store
        .verify_at(
            &minted.ticket,
            Some("GOAT2://APP"),
            true,
            t0 + Duration::from_secs(10),
        )
        .unwrap();
    let auth2 = store
        .verify_at(
            &minted.ticket,
            Some("goat2://app"),
            true,
            t0 + Duration::from_secs(20),
        )
        .unwrap();
    assert_eq!(auth1.owner, auth2.owner);
    assert!(!*auth1.stop_rx.borrow());
    drop(auth2);

    // Expiry refuses new requests only: streams the ticket opened get no stop signal and keep their channel open,
    // and the record stays revocable while they hold it (GOAT 1 ends live media on revocation, not expiry).
    let expired_at = t0 + Duration::from_secs(601);
    assert!(
        store
            .verify_at(&minted.ticket, Some("goat2://app"), true, expired_at)
            .is_none()
    );
    assert!(!*auth1.stop_rx.borrow());
    assert_eq!(auth1.stop_rx.has_changed().ok(), Some(false));
    assert_eq!(store.ticket_count(), 1);
    assert!(store.revoke(&minted.ticket));
    assert!(*auth1.stop_rx.borrow());
    assert_eq!(store.ticket_count(), 0);

    // An expired record no stream holds any more is pruned at the next mint.
    let idle = store.mint_at(None, t0).unwrap();
    let held = store.mint_at(None, t0).unwrap();
    let held_auth = store.verify_at(&held.ticket, None, false, t0).unwrap();
    let _fresh = store.mint_at(None, expired_at).unwrap();
    assert_eq!(store.ticket_count(), 2, "held (expired, streaming) + fresh");
    assert!(
        store
            .verify_at(&idle.ticket, None, false, expired_at)
            .is_none()
    );
    assert!(
        store
            .verify_at(&held.ticket, None, false, expired_at)
            .is_none()
    );
    drop(held_auth);
    let _next = store.mint_at(None, expired_at).unwrap();
    assert_eq!(store.ticket_count(), 2, "fresh + next");

    // Explicit revocation signals stop_rx immediately.
    let minted2 = store.mint_at(None, t0).unwrap();
    let auth3 = store.verify_at(&minted2.ticket, None, true, t0).unwrap();
    assert!(store.revoke(&minted2.ticket));
    assert!(*auth3.stop_rx.borrow());
    assert!(store.verify_at(&minted2.ticket, None, true, t0).is_none());
}

/// Streams a lost client left behind keep their expired ticket; at the cap the longest-expired of those are ended
/// first, so they can never block new tickets, while live tickets still hit the cap.
#[test]
fn ticket_cap_evicts_the_longest_expired_streaming_tickets_first() {
    let store = MediaTicketStore::new(Duration::from_secs(600));
    let t0 = Instant::now();
    let held: Vec<_> = (0..MAX_MEDIA_TICKETS as u64)
        .map(|i| {
            let at = t0 + Duration::from_millis(i);
            let minted = store.mint_at(None, at).unwrap();
            store.verify_at(&minted.ticket, None, false, at).unwrap()
        })
        .collect();
    assert_eq!(
        store.mint_at(None, t0 + Duration::from_secs(1)).err(),
        Some(StatusCode::TOO_MANY_REQUESTS)
    );

    let all_expired = t0 + Duration::from_secs(602);
    store.mint_at(None, all_expired).unwrap();
    assert!(
        *held[0].stop_rx.borrow(),
        "the longest-expired stream is ended"
    );
    assert!(held[1..].iter().all(|auth| !*auth.stop_rx.borrow()));
    assert_eq!(store.ticket_count(), MAX_MEDIA_TICKETS);
}

#[tokio::test]
async fn mjpeg_still_frame_tracker_repeats_last_complete_part_once() {
    let body = b"JPEGDATA";
    let part = format!(
        "--frame\r\nContent-Length: {}\r\n\r\nJPEGDATA\r\n",
        body.len()
    )
    .into_bytes();

    let mut tracker = MjpegPartTracker::new();
    tracker.feed(axum::body::Bytes::copy_from_slice(&part[..12]));
    assert!(!tracker.has_still());
    tracker.feed(axum::body::Bytes::copy_from_slice(&part[12..]));
    assert!(tracker.has_still());

    let (tx, rx) = mpsc::channel(4);
    let (_stop_tx, stop_rx) = watch::channel(false);
    let mut out = repeat_still_frame_channel(rx, stop_rx, Duration::from_millis(50));

    tx.send(Ok(part.clone())).await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(1), out.recv())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(first, part);

    // After 50ms of silence, the last complete part is re-emitted once.
    let repeated = tokio::time::timeout(Duration::from_secs(1), out.recv())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(repeated, part);

    // No second repeat without another upstream frame.
    assert!(
        tokio::time::timeout(Duration::from_millis(120), out.recv())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn control_plane_auth_cors_and_sse_events() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "secret-ui-token".to_owned());
    let tickets = MediaTicketStore::default();
    let state = ProxyState {
        serve_emu_idle: Default::default(),
        service: svc.clone(),
        http_guard: test_guard(),
        tickets: tickets.clone(),
        input_tickets: MediaTicketStore::new(crate::physical_ios::INPUT_TICKET_TTL),
        peers: WebRtcPeerRegistry::new(),
        http: super::proxy::build_hub_http_client(),
        ws_ping_interval: super::proxy::DEFAULT_WS_PING_INTERVAL,
        ws_pong_timeout: super::proxy::DEFAULT_WS_PONG_TIMEOUT,
        adb_rate_limiter: Default::default(),
    };
    let (addr, server) = spawn_router(router_with_state(state)).await;
    let client = reqwest::Client::new();
    let base = format!("http://{addr}");

    // Unauthenticated -> 401.
    let r = client
        .get(format!("{base}/api/device/state"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

    // OPTIONS preflight with allowed origin -> 204 with echoed Origin.
    let pre = client
        .request(reqwest::Method::OPTIONS, format!("{base}/api/device/state"))
        .header(ORIGIN, "goat2://app")
        .send()
        .await
        .unwrap();
    assert_eq!(pre.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        pre.headers()
            .get(ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("goat2://app")
    );

    // Authenticated state + ticket minting.
    let st = client
        .get(format!("{base}/api/device/state"))
        .header(AUTHORIZATION, "Bearer secret-ui-token")
        .send()
        .await
        .unwrap();
    assert_eq!(st.status(), StatusCode::OK);

    let ticket_resp = client
        .post(format!("{base}/api/device-hub/ticket"))
        .header(AUTHORIZATION, "Bearer secret-ui-token")
        .header(ORIGIN, "goat2://app")
        .send()
        .await
        .unwrap();
    assert_eq!(ticket_resp.status(), StatusCode::OK);
    let minted: MintedMediaTicket = ticket_resp.json().await.unwrap();

    // SSE accepts ?wsTicket= and emits initial `event: state` snapshot.
    let mut sse = client
        .get(format!(
            "{base}/api/device/events?wsTicket={}",
            minted.ticket
        ))
        .header(ORIGIN, "goat2://app")
        .send()
        .await
        .unwrap();
    assert_eq!(sse.status(), StatusCode::OK);
    let first_chunk = tokio::time::timeout(Duration::from_secs(2), sse.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&first_chunk);
    assert!(text.contains("event: state"));
    assert!(text.contains("hubBasePath"));

    server.abort();
}

#[tokio::test]
async fn proxy_allowlist_header_stripping_screenshot_webrtc_and_ws() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(
        tmp.path().to_path_buf(),
        "ui-secret".to_owned(),
        fake.clone(),
    );
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;
    let client = reqwest::Client::new();
    let base = format!("http://{addr}");

    // Unlisted path -> 404; wrong method -> 405; hub not running -> 503.
    let r404 = client
        .get(format!("{base}/api/device-hub/vendor/serve-sim/exec"))
        .header(AUTHORIZATION, "Bearer ui-secret")
        .send()
        .await
        .unwrap();
    assert_eq!(r404.status(), StatusCode::NOT_FOUND);

    let r405 = client
        .post(format!("{base}/api/device-hub/api/devices"))
        .header(AUTHORIZATION, "Bearer ui-secret")
        .send()
        .await
        .unwrap();
    assert_eq!(r405.status(), StatusCode::METHOD_NOT_ALLOWED);

    let r503 = client
        .get(format!("{base}/api/device-hub/api/devices"))
        .header(AUTHORIZATION, "Bearer ui-secret")
        .send()
        .await
        .unwrap();
    assert_eq!(r503.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(fake.hub_starts(), 0);

    // Device support on: the service starts the fake hub and lists its simulator.
    enable_device_support(&svc, false).await;
    assert_eq!(fake.hub_starts(), 1);

    let minted = tickets.mint(None).unwrap();
    let proxied = client
        .get(format!(
            "{base}/api/device-hub/api/devices?wsTicket={}&hostId=local&foo=bar",
            minted.ticket
        ))
        .header(COOKIE, "session=secret")
        .send()
        .await
        .unwrap();
    assert_eq!(proxied.status(), StatusCode::OK);
    assert_eq!(
        proxied
            .headers()
            .get(CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store, no-transform")
    );
    let body: serde_json::Value = proxied.json().await.unwrap();
    assert_eq!(body["simulators"][0]["id"], SIM);
    let log = fake.hub().log();
    assert!(
        log.requests.iter().any(|r| r == "GET /api/devices?foo=bar"),
        "hub saw {:?}",
        log.requests
    );
    assert_eq!(log.leaked_credentials, 0);

    // Screenshot interception goes through DeviceService and returns the hub's PNG.
    let shot = client
        .get(format!(
            "{base}/api/device-hub/vendor/serve-sim/api/screenshot?device={SIM}&wsTicket={}",
            minted.ticket
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(shot.status(), StatusCode::OK);
    assert_eq!(
        shot.bytes().await.unwrap().as_ref(),
        fake_png(390, 844).as_slice()
    );
    assert_eq!(fake.hub().log().screenshots, vec![SIM.to_owned()]);

    // WebRTC body > 64 KiB -> 413 Payload Too Large.
    let huge = "x".repeat(SIGNAL_MAX_BYTES + 16);
    let r413 = client
        .post(offer_url(&base, &minted.ticket))
        .body(huge)
        .send()
        .await
        .unwrap();
    assert_eq!(r413.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // WebRTC max 16 peers -> 17th offer returns 429 Too Many Requests and never reaches the hub.
    for i in 0..MAX_PEERS_PER_SESSION {
        let ok = post_offer(&client, &base, &minted.ticket, &format!("peer-{i}")).await;
        assert_eq!(ok.status(), StatusCode::OK);
    }
    let r429 = post_offer(&client, &base, &minted.ticket, "peer-overflow").await;
    assert_eq!(r429.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(fake.hub().log().webrtc_offers.len(), MAX_PEERS_PER_SESSION);

    // Bidirectional WS proxy forwards text and binary frames.
    let ws_url = format!(
        "ws://{addr}/api/device-hub/vendor/serve-sim/helper/ws?wsTicket={}",
        minted.ticket
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    ws.send(TungMsg::Text("hello".into())).await.unwrap();
    let msg = ws.next().await.unwrap().unwrap();
    assert_eq!(msg.to_text().unwrap(), "echo:hello");
    ws.send(TungMsg::Binary(vec![1, 2, 3, 4].into()))
        .await
        .unwrap();
    let bin = ws.next().await.unwrap().unwrap();
    assert_eq!(bin.into_data().as_ref(), &[1, 2, 3, 4]);
    let _ = ws.close(None).await;

    // Revoking the ticket closes every upstream peer on the hub and frees the slots.
    let ticket_owner = tickets.verify(&minted.ticket, None, false).unwrap().owner;
    assert_eq!(peers.active_slots(&ticket_owner), MAX_PEERS_PER_SESSION);
    assert!(tickets.revoke(&minted.ticket));
    let deadline = Instant::now() + Duration::from_secs(10);
    while (fake.hub().log().webrtc_closes.len() < MAX_PEERS_PER_SESSION
        || peers.active_slots(&ticket_owner) > 0)
        && Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let closes = fake.hub().log().webrtc_closes;
    assert_eq!(closes.len(), MAX_PEERS_PER_SESSION);
    assert!(closes.iter().all(|(udid, _)| udid == SIM));
    assert_eq!(peers.active_slots(&ticket_owner), 0);
    assert_eq!(fake.hub().log().leaked_credentials, 0);

    server.abort();
    svc.shutdown_all().await;
}

/// R3-P2-1: an offer refused at the peer cap must not leave its per-peer lock in the registry, or a client that
/// retries with fresh session ids grows the lock map without bound.
#[tokio::test]
async fn webrtc_offers_refused_at_the_peer_cap_leave_no_lock_behind() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(
        tmp.path().to_path_buf(),
        "ui-secret".to_owned(),
        fake.clone(),
    );
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;
    enable_device_support(&svc, false).await;
    let client = reqwest::Client::new();
    let base = format!("http://{addr}");
    let minted = tickets.mint(None).unwrap();

    for i in 0..MAX_PEERS_PER_SESSION {
        let ok = post_offer(&client, &base, &minted.ticket, &format!("peer-{i}")).await;
        assert_eq!(ok.status(), StatusCode::OK);
    }
    // Accepted peers keep their lock while their close watcher lives.
    assert_eq!(peers.lock_count(), MAX_PEERS_PER_SESSION);

    for i in 0..32 {
        let refused = post_offer(&client, &base, &minted.ticket, &format!("overflow-{i}")).await;
        assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    }
    assert_eq!(peers.lock_count(), MAX_PEERS_PER_SESSION);
    assert_eq!(fake.hub().log().webrtc_offers.len(), MAX_PEERS_PER_SESSION);

    server.abort();
    svc.shutdown_all().await;
}

struct FixedOriginHost {
    origin: String,
    inner: Arc<FakeDeviceHost>,
}

#[async_trait::async_trait]
impl super::host::DeviceHost for FixedOriginHost {
    async fn summary(&self) -> super::DeviceHostSummary {
        self.inner.summary().await
    }
    fn diagnostics(&self) -> super::DeviceHostDiagnostics {
        self.inner.diagnostics()
    }
    fn platform_availability(
        &self,
        platform: super::DevicePlatform,
    ) -> super::DevicePlatformAvailability {
        self.inner.platform_availability(platform)
    }
    fn http(&self) -> &reqwest::Client {
        self.inner.http()
    }
    async fn hub_origin(&self) -> Option<String> {
        Some(self.origin.clone())
    }
    async fn ensure_ready(
        &self,
        _on_phase: super::host::HostPhaseFn<'_>,
    ) -> Result<super::local_host::LocalHostReady, super::DeviceError> {
        Ok(super::local_host::LocalHostReady {
            origin: self.origin.clone(),
            node_path: None,
            helpers: super::toolchain::DeviceHelperPaths::default(),
        })
    }
    async fn ensure_agent_ready(
        &self,
        on_phase: super::host::HostPhaseFn<'_>,
    ) -> Result<super::local_host::LocalHostAgentReady, super::DeviceError> {
        self.inner.ensure_agent_ready(on_phase).await
    }
    async fn current_agent_endpoint(&self) -> Option<super::local_host::AgentDaemonEndpoint> {
        self.inner.current_agent_endpoint().await
    }
    async fn install_tool(
        &self,
        tool: super::toolchain::DeviceToolKind,
    ) -> Result<(), super::DeviceError> {
        self.inner.install_tool(tool).await
    }
    async fn stop_hub(&self) {
        self.inner.stop_hub().await;
    }
    async fn stop_agent(&self) {
        self.inner.stop_agent().await;
    }
    async fn shutdown(&self) {
        self.inner.shutdown().await;
    }
    async fn close_agent_session(
        &self,
        target: &super::agent::AgentSessionTarget,
        authority: Option<&super::local_host::AgentDaemonEndpoint>,
        issued_config: Option<&std::path::Path>,
    ) -> Result<super::agent::AgentCloseResult, super::DeviceError> {
        self.inner
            .close_agent_session(target, authority, issued_config)
            .await
    }
}

async fn wait_until_cond(mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cond() {
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    true
}

#[tokio::test]
async fn avcc_stream_forwards_unbuffered_and_tears_down_on_disconnect_and_revocation() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(
        tmp.path().to_path_buf(),
        "ui-secret".to_owned(),
        fake.clone(),
    );
    enable_device_support(&svc, false).await;
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;
    let client = super::proxy::build_hub_http_client();
    let base = format!("http://{addr}");

    let ticket_a = tickets.mint(None).unwrap().ticket;
    let avcc_url = |ticket: &str| {
        format!("{base}/api/device-hub/vendor/serve-sim/helper/{SIM}/stream.avcc?wsTicket={ticket}")
    };

    // 1) First AVCC chunk arrives immediately while the upstream stream stays open, and dropping
    //    the client body tears down the upstream stream and releases the ticket hold.
    let mut resp_a = client.get(avcc_url(&ticket_a)).send().await.unwrap();
    assert_eq!(resp_a.status(), StatusCode::OK);
    let chunk = tokio::time::timeout(Duration::from_secs(2), resp_a.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(chunk.len() > 5, "expected framed AVCC chunk");
    assert_eq!(chunk[4], 0x02);
    assert!(
        std::str::from_utf8(&chunk[5..])
            .unwrap_or("")
            .starts_with("avcc-nal-")
    );
    assert_eq!(fake.hub().active_streams(), 1);
    drop(resp_a);
    assert!(
        wait_until_cond(|| fake.hub().active_streams() == 0).await,
        "client disconnect must close upstream AVCC stream"
    );
    assert!(
        wait_until_cond(|| tickets.stream_holds(&ticket_a) == Some(0)).await,
        "client disconnect must release ticket stop_rx"
    );

    // 2) Revoking the ticket ends the live AVCC response and closes the upstream stream.
    let ticket_b = tickets.mint(None).unwrap().ticket;
    let mut resp_b = client.get(avcc_url(&ticket_b)).send().await.unwrap();
    assert_eq!(resp_b.status(), StatusCode::OK);
    let _first = tokio::time::timeout(Duration::from_secs(2), resp_b.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(fake.hub().active_streams(), 1);
    assert!(tickets.revoke(&ticket_b));
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match resp_b.chunk().await {
                Ok(None) | Err(_) => break true,
                Ok(Some(_)) => {}
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(ended, "ticket revocation must terminate AVCC stream");
    assert!(
        wait_until_cond(|| fake.hub().active_streams() == 0).await,
        "ticket revocation must tear down upstream AVCC stream"
    );

    server.abort();
    svc.shutdown_all().await;
}

#[tokio::test]
async fn mjpeg_split_chunks_repeat_still_frame_and_stop_on_revoke_and_disconnect() {
    use std::convert::Infallible;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::body::{Body, Bytes};
    use axum::http::header::CONTENT_TYPE;
    use axum::response::IntoResponse;
    use axum::routing::get;

    // 1) MjpegPartTracker handles headers, CRLF, and body split across 3-byte chunks.
    let body = b"SPLIT_JPEG_PAYLOAD";
    let part = format!(
        "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\nSPLIT_JPEG_PAYLOAD\r\n",
        body.len()
    )
    .into_bytes();
    let mut tracker = MjpegPartTracker::new();
    for piece in part.chunks(3) {
        tracker.feed(Bytes::copy_from_slice(piece));
    }
    assert!(tracker.has_still());
    let reassembled: Vec<u8> = tracker
        .take_still()
        .unwrap()
        .into_iter()
        .flat_map(|b| b.to_vec())
        .collect();
    assert_eq!(reassembled, part);

    // 2) End-to-end MJPEG proxy through a hub that emits one split frame and then stays silent:
    //    verifies still-frame repeat, single-shot repeat, revocation teardown, and disconnect teardown.
    let active = Arc::new(AtomicUsize::new(0));
    let active_for_hub = active.clone();
    let part_bytes = Bytes::from(part.clone());
    let hub_app = Router::new().route(
        "/vendor/serve-sim/helper/{udid}/stream.mjpeg",
        get(move || {
            let active = active_for_hub.clone();
            let part_bytes = part_bytes.clone();
            async move {
                struct Guard(Arc<AtomicUsize>);
                impl Drop for Guard {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::SeqCst);
                    }
                }
                active.fetch_add(1, Ordering::SeqCst);
                let guard = Guard(active);
                let split_at = 17;
                let chunks = vec![part_bytes.slice(..split_at), part_bytes.slice(split_at..)];
                let stream = futures_util::stream::unfold(
                    (guard, chunks.into_iter()),
                    |(guard, mut iter)| async move {
                        if let Some(chunk) = iter.next() {
                            return Some((Ok::<Bytes, Infallible>(chunk), (guard, iter)));
                        }
                        std::future::pending::<()>().await;
                        None
                    },
                );
                (
                    [(CONTENT_TYPE, "multipart/x-mixed-replace; boundary=frame")],
                    Body::from_stream(stream),
                )
                    .into_response()
            }
        }),
    );
    let (hub_addr, hub_server) = spawn_router(hub_app).await;
    let hub_origin = format!("http://{hub_addr}");

    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake);
    let custom_host = Arc::new(FixedOriginHost {
        origin: hub_origin,
        inner: FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]),
    });
    let svc2 = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), custom_host);
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) =
        spawn_router(router_with_state(proxy_state(&svc2, &tickets, &peers))).await;
    let client = super::proxy::build_hub_http_client();
    let base = format!("http://{addr}");

    let ticket1 = tickets.mint(None).unwrap().ticket;
    let url1 = format!(
        "{base}/api/device-hub/vendor/serve-sim/helper/{SIM}/stream.mjpeg?wsTicket={ticket1}"
    );
    let mut resp1 = client.get(&url1).send().await.unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);
    let mut collected = Vec::new();
    let target_len = part.len() * 2;
    let deadline = Instant::now() + Duration::from_secs(3);
    while collected.len() < target_len && Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, resp1.chunk()).await {
            Ok(Ok(Some(chunk))) => collected.extend_from_slice(&chunk),
            _ => break,
        }
    }
    assert_eq!(
        collected.len(),
        target_len,
        "expected initial split frame plus single still-frame repeat"
    );
    assert_eq!(&collected[..part.len()], part.as_slice());
    assert_eq!(&collected[part.len()..], part.as_slice());
    // No second repeat without another upstream frame.
    assert!(
        tokio::time::timeout(Duration::from_millis(200), resp1.chunk())
            .await
            .is_err()
    );
    assert_eq!(active.load(Ordering::SeqCst), 1);

    // Revoking ticket1 terminates the response and drops the upstream stream.
    assert!(tickets.revoke(&ticket1));
    let ended = tokio::time::timeout(Duration::from_secs(3), resp1.chunk())
        .await
        .unwrap();
    assert!(matches!(ended, Ok(None) | Err(_)));
    assert!(
        wait_until_cond(|| active.load(Ordering::SeqCst) == 0).await,
        "revoking MJPEG ticket must close upstream"
    );

    // Client disconnect also tears down the upstream stream immediately.
    let ticket2 = tickets.mint(None).unwrap().ticket;
    let url2 = format!(
        "{base}/api/device-hub/vendor/serve-sim/helper/{SIM}/stream.mjpeg?wsTicket={ticket2}"
    );
    let mut resp2 = client.get(&url2).send().await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    let _ = tokio::time::timeout(Duration::from_secs(2), resp2.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(active.load(Ordering::SeqCst), 1);
    drop(resp2);
    assert!(
        wait_until_cond(|| active.load(Ordering::SeqCst) == 0).await,
        "disconnecting MJPEG client must close upstream"
    );

    server.abort();
    hub_server.abort();
    svc.shutdown_all().await;
    svc2.shutdown_all().await;
}

#[tokio::test]
async fn ws_proxy_is_full_duplex_handles_bursts_ping_pong_close_and_revocation() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use axum::extract::ws::{Message as AxumMsg, WebSocketUpgrade};
    use axum::routing::get;

    // 1) Burst (>16 frames), Ping/Pong, and Close propagation over FakeDeviceHost.
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, false).await;
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;

    let ticket = tickets.mint(None).unwrap().ticket;
    let ws_url = format!("ws://{addr}/api/device-hub/vendor/serve-sim/helper/ws?wsTicket={ticket}");
    let (mut ws, _) = tokio_tungstenite::connect_async_with_config(&ws_url, None, true)
        .await
        .unwrap();
    for i in 0..48u32 {
        ws.feed(TungMsg::Binary(i.to_be_bytes().to_vec().into()))
            .await
            .unwrap();
    }
    ws.flush().await.unwrap();
    for i in 0..48u32 {
        let msg = tokio::time::timeout(Duration::from_secs(3), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(msg.into_data().as_ref(), &i.to_be_bytes());
    }
    // Ping -> Pong roundtrip through proxy.
    ws.send(TungMsg::Ping(b"touch-ping".to_vec().into()))
        .await
        .unwrap();
    let pong = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(pong, TungMsg::Pong(data) if data.as_ref() == b"touch-ping"));
    let _ = ws.close(None).await;
    assert!(
        wait_until_cond(|| tickets.stream_holds(&ticket) == Some(0)).await,
        "closing WS must release ticket stop_rx"
    );

    // 2) True full-duplex independence + revocation + close teardown via custom upstream WS server.
    let received_touches = Arc::new(AtomicUsize::new(0));
    let upstream_closed = Arc::new(AtomicBool::new(false));
    let (touches_done_tx, mut touches_done_rx) = mpsc::channel::<()>(1);
    let touches_done_tx = Arc::new(touches_done_tx);

    let recv_for_ws = received_touches.clone();
    let closed_for_ws = upstream_closed.clone();
    let done_tx_for_ws = touches_done_tx.clone();
    let custom_ws_app = Router::new().route(
        "/vendor/serve-sim/helper/ws",
        get(move |ws: WebSocketUpgrade| {
            let recv_for_ws = recv_for_ws.clone();
            let closed_for_ws = closed_for_ws.clone();
            let done_tx_for_ws = done_tx_for_ws.clone();
            async move {
                ws.on_upgrade(move |socket| async move {
                    let (mut tx, mut rx) = socket.split();
                    // Flood large downstream frames to induce backpressure on up_to_client
                    // when the test client stops draining its read half.
                    let flood = tokio::spawn(async move {
                        let big = axum::body::Bytes::from(vec![0xABu8; 64 * 1024]);
                        for _ in 0..64 {
                            if tx.send(AxumMsg::Binary(big.clone())).await.is_err() {
                                break;
                            }
                        }
                        std::future::pending::<()>().await;
                    });
                    while let Some(Ok(msg)) = rx.next().await {
                        match msg {
                            AxumMsg::Binary(b)
                                if b.starts_with(b"touch:")
                                    && recv_for_ws.fetch_add(1, Ordering::SeqCst) + 1 == 32 =>
                            {
                                let _ = done_tx_for_ws.try_send(());
                            }
                            AxumMsg::Close(_) => break,
                            _ => {}
                        }
                    }
                    flood.abort();
                    closed_for_ws.store(true, Ordering::SeqCst);
                })
            }
        }),
    );
    let (up_addr, up_server) = spawn_router(custom_ws_app).await;
    let up_origin = format!("http://{up_addr}");

    let ws_host = Arc::new(FixedOriginHost {
        origin: up_origin,
        inner: FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]),
    });
    let svc2 = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), ws_host);
    let tickets2 = MediaTicketStore::default();
    let peers2 = WebRtcPeerRegistry::new();
    let (proxy_addr, proxy_server) =
        spawn_router(router_with_state(proxy_state(&svc2, &tickets2, &peers2))).await;

    let ticket2 = tickets2.mint(None).unwrap().ticket;
    let url2 =
        format!("ws://{proxy_addr}/api/device-hub/vendor/serve-sim/helper/ws?wsTicket={ticket2}");
    let (client_ws, _) = tokio_tungstenite::connect_async_with_config(&url2, None, true)
        .await
        .unwrap();
    let (mut client_tx, mut client_rx) = client_ws.split();

    // Deliberately DO NOT read `client_rx` while sending 32 touch packets upstream!
    // Under a single serialized select! loop, downstream flood backpressure would stall client_to_up.
    for i in 0..32u32 {
        let payload = format!("touch:{i}").into_bytes();
        client_tx
            .send(TungMsg::Binary(payload.into()))
            .await
            .unwrap();
    }
    tokio::time::timeout(Duration::from_secs(3), touches_done_rx.recv())
        .await
        .expect("touch frames must arrive upstream even while downstream read is stalled")
        .unwrap();
    assert_eq!(received_touches.load(Ordering::SeqCst), 32);

    // Revoking the ticket closes BOTH upstream and client sockets promptly.
    assert!(tickets2.revoke(&ticket2));
    assert!(
        wait_until_cond(|| upstream_closed.load(Ordering::SeqCst)).await,
        "WS revocation must close upstream socket"
    );
    let client_ended = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(item) = client_rx.next().await {
            if matches!(item, Ok(TungMsg::Close(_)) | Err(_)) {
                return true;
            }
        }
        true
    })
    .await
    .unwrap_or(false);
    assert!(client_ended, "WS revocation must close client socket");

    proxy_server.abort();
    up_server.abort();
    server.abort();
    svc.shutdown_all().await;
    svc2.shutdown_all().await;
}

#[tokio::test]
async fn android_offer_waits_for_forward_baseline() {
    let fake = FakeDeviceHost::new(vec![
        FakeHubDevice::android("emulator-5554", "Pixel").booted(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "test".into(), fake.clone());
    enable_device_support(&svc, false).await;
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let mut state = proxy_state(&svc, &tickets, &peers);
    state.serve_emu_idle =
        super::serve_emu_idle::ServeEmuViewerTracker::with_snapshot_hook(Arc::new({
            let entered = entered.clone();
            let release = release.clone();
            move |_| {
                let entered = entered.clone();
                let release = release.clone();
                Box::pin(async move {
                    entered.notify_one();
                    release.notified().await;
                    Default::default()
                })
            }
        }));
    let (addr, server) = spawn_router(router_with_state(state)).await;
    let ticket = tickets.mint(None).unwrap().ticket;
    let offer = tokio::spawn(async move {
        super::proxy::build_hub_http_client().post(format!("http://{addr}/api/device-hub/vendor/serve-emu/webrtc/offer?device=emulator-5554&wsTicket={ticket}"))
            .json(&json!({"sessionId":"ordering"})).send().await.unwrap().status()
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    assert!(fake.hub().log().webrtc_offers.is_empty());
    release.notify_one();
    assert_eq!(offer.await.unwrap(), StatusCode::OK);
    assert_eq!(fake.hub().log().webrtc_offers.len(), 1);
    server.abort();
    svc.shutdown_all().await;
}

#[tokio::test]
async fn android_serve_emu_proxy_routes_methods_and_webrtc_ticket_ownership() {
    let emu_id = "emulator-5554";
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::android(emu_id, "Pixel 9").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(
        tmp.path().to_path_buf(),
        "ui-secret".to_owned(),
        fake.clone(),
    );
    enable_device_support(&svc, false).await;
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;
    let client = super::proxy::build_hub_http_client();
    let base = format!("http://{addr}");

    let ticket = tickets.mint(Some("goat2://app".to_owned())).unwrap().ticket;
    let owner = tickets
        .verify(&ticket, Some("goat2://app"), true)
        .unwrap()
        .owner;

    // GET read-only route succeeds.
    let dev_resp = client
        .get(format!(
            "{base}/api/device-hub/vendor/serve-emu/api/devices?wsTicket={ticket}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(dev_resp.status(), StatusCode::OK);

    // GET on mutable-only WebRTC route -> 405 Method Not Allowed.
    let bad_method = client
        .get(format!(
            "{base}/api/device-hub/vendor/serve-emu/webrtc/offer?device={emu_id}&wsTicket={ticket}"
        ))
        .header(ORIGIN, "goat2://app")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_method.status(), StatusCode::METHOD_NOT_ALLOWED);

    // POST mutable settings requires Origin for origin-bound ticket.
    let no_origin = client
        .post(format!(
            "{base}/api/device-hub/vendor/serve-emu/api/stream-settings?wsTicket={ticket}"
        ))
        .json(&json!({ "fps": 60 }))
        .send()
        .await
        .unwrap();
    assert_eq!(no_origin.status(), StatusCode::UNAUTHORIZED);

    let with_origin = client
        .post(format!(
            "{base}/api/device-hub/vendor/serve-emu/api/stream-settings?wsTicket={ticket}"
        ))
        .header(ORIGIN, "goat2://app")
        .json(&json!({ "fps": 60 }))
        .send()
        .await
        .unwrap();
    assert_eq!(with_origin.status(), StatusCode::OK);

    // Android WebRTC offer/close ticket ownership keyed by ?device=.
    let emu_offer = client
        .post(format!(
            "{base}/api/device-hub/vendor/serve-emu/webrtc/offer?device={emu_id}&wsTicket={ticket}"
        ))
        .header(ORIGIN, "goat2://app")
        .json(&json!({ "sessionId": "emu-peer-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(emu_offer.status(), StatusCode::OK);
    assert_eq!(peers.active_slots(&owner), 1);

    // Expire ticket: closing another device is refused, closing own device succeeds.
    tickets.expire_now(&ticket);
    let wrong_device_close = client
        .post(format!(
            "{base}/api/device-hub/vendor/serve-emu/webrtc/close?device=emulator-9999&wsTicket={ticket}"
        ))
        .header(ORIGIN, "goat2://app")
        .json(&json!({ "sessionId": "emu-peer-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_device_close.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(peers.active_slots(&owner), 1);

    let own_close = client
        .post(format!(
            "{base}/api/device-hub/vendor/serve-emu/webrtc/close?device={emu_id}&wsTicket={ticket}"
        ))
        .header(ORIGIN, "goat2://app")
        .json(&json!({ "sessionId": "emu-peer-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(own_close.status(), StatusCode::OK);
    assert_eq!(peers.active_slots(&owner), 0);
    assert_eq!(
        fake.hub().log().webrtc_closes,
        vec![(emu_id.to_owned(), "emu-peer-1".to_owned())]
    );

    // Android WS route forwards frames cleanly.
    let ticket_ws = tickets.mint(None).unwrap().ticket;
    let emu_ws_url = format!("ws://{addr}/api/device-hub/vendor/serve-emu/ws?wsTicket={ticket_ws}");
    let (mut ws, _) = tokio_tungstenite::connect_async_with_config(&emu_ws_url, None, true)
        .await
        .unwrap();
    ws.send(TungMsg::Text("emu-ping".into())).await.unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(reply.to_text().unwrap(), "echo:emu-ping");
    let _ = ws.close(None).await;

    server.abort();
    svc.shutdown_all().await;
}

#[tokio::test]
async fn orphaned_webrtc_peer_expires_and_releases_its_slot() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, false).await;
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::with_max_lifetime(Duration::from_millis(80));
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;
    let ticket = tickets.mint(None).unwrap().ticket;
    let owner = tickets.verify(&ticket, None, false).unwrap().owner;
    let response = post_offer(
        &reqwest::Client::new(),
        &format!("http://{addr}"),
        &ticket,
        "orphan",
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(peers.active_slots(&owner), 1);
    tokio::time::timeout(Duration::from_secs(5), async {
        while peers.active_slots(&owner) != 0 || peers.lock_count() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("orphan peer was not reclaimed");
    assert_eq!(
        fake.hub().log().webrtc_closes,
        vec![(SIM.to_owned(), "orphan".to_owned())]
    );
    server.abort();
    svc.shutdown_all().await;
}

#[tokio::test]
async fn ws_idle_ping_reclaims_unresponsive_client_and_keeps_live_client_alive() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, false).await;
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let mut state = proxy_state(&svc, &tickets, &peers);
    state.ws_ping_interval = Duration::from_millis(60);
    state.ws_pong_timeout = Duration::from_millis(80);
    let (addr, server) = spawn_router(router_with_state(state)).await;

    // 1) Unresponsive client: connect WS and deliberately stop polling its read half so it never
    //    answers the proxy's keepalive Ping; proxy must close it and release the ticket stop_rx.
    let dead_ticket = tickets.mint(None).unwrap().ticket;
    let dead_url =
        format!("ws://{addr}/api/device-hub/vendor/serve-sim/helper/ws?wsTicket={dead_ticket}");
    let (_dead_ws, _) = tokio_tungstenite::connect_async_with_config(&dead_url, None, true)
        .await
        .unwrap();
    assert!(
        wait_until_cond(|| tickets.stream_holds(&dead_ticket) == Some(1)).await,
        "WS connection must hold its ticket while alive"
    );
    assert!(
        wait_until_cond(|| tickets.stream_holds(&dead_ticket) == Some(0)).await,
        "unresponsive WS client must be reclaimed after ping+pong timeout"
    );

    // 2) Live client that answers Ping frames stays connected past >2x (ping_interval + pong_timeout).
    let live_ticket = tickets.mint(None).unwrap().ticket;
    let live_url =
        format!("ws://{addr}/api/device-hub/vendor/serve-sim/helper/ws?wsTicket={live_ticket}");
    let (mut live_ws, _) = tokio_tungstenite::connect_async_with_config(&live_url, None, true)
        .await
        .unwrap();
    let keep_until = Instant::now() + Duration::from_millis(320);
    let mut saw_keepalive_ping = false;
    while Instant::now() < keep_until {
        let remaining = keep_until.saturating_duration_since(Instant::now());
        if let Ok(Some(Ok(msg))) = tokio::time::timeout(remaining, live_ws.next()).await {
            if let TungMsg::Ping(payload) = msg {
                saw_keepalive_ping = true;
                live_ws.send(TungMsg::Pong(payload)).await.unwrap();
            } else {
                panic!("unexpected frame on idle live WS: {msg:?}");
            }
        }
    }
    assert!(saw_keepalive_ping, "proxy must emit keepalive Ping frames");
    // Connection is still alive and echoes traffic cleanly.
    live_ws
        .send(TungMsg::Text("still-here".into()))
        .await
        .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match live_ws.next().await.unwrap().unwrap() {
                TungMsg::Ping(p) => live_ws.send(TungMsg::Pong(p)).await.unwrap(),
                other => break other,
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(reply.to_text().unwrap(), "echo:still-here");
    let _ = live_ws.close(None).await;

    server.abort();
    svc.shutdown_all().await;
}

#[tokio::test]
async fn android_agent_session_close_archive_and_idle_ttl_reclaim_daemon_without_stopping_emulator()
{
    let id = "emulator-5554";
    let fake = FakeDeviceHost::with_android(vec![FakeHubDevice::android(id, "Pixel").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host_and_idle_config(
        tmp.path().to_path_buf(),
        "ui".into(),
        fake.clone(),
        super::DeviceIdleConfig {
            agent_idle_timeout: Duration::from_millis(60),
            hub_idle_timeout: Duration::from_secs(60),
        },
    );
    enable_device_support(&svc, true).await;
    svc.open(super::DeviceOpenInput {
        thread_id: "t-android".into(),
        host_id: None,
        device_id: id.into(),
        platform: super::DevicePlatform::Android,
        boot: Some(true),
    })
    .await
    .unwrap();
    svc.agent_target(
        "t-android",
        "local",
        id,
        super::DevicePlatform::Android,
        None,
    )
    .await
    .unwrap();
    assert!(fake.agent_running().await);
    let stops_before_release = fake.agent_stops();
    svc.release_thread_if("t-android", || true).await;
    assert!(svc.sessions_for_thread("t-android").await.is_empty());
    assert!(!fake.agent().closed_sessions().is_empty());
    assert!(wait_until_cond(|| fake.agent_stops() > stops_before_release).await);
    assert!(!fake.agent_running().await);
    assert!(fake.hub().log().shutdowns.is_empty());
    svc.shutdown_all().await;
}

#[tokio::test]
async fn android_shutdown_refuses_physical_and_external_emulators_unless_explicit_stop() {
    let fake = FakeDeviceHost::with_android(vec![
        FakeHubDevice::android("R5CT12345AB", "phone")
            .booted()
            .physical(),
        FakeHubDevice::android("emulator-5554", "external").booted(),
        FakeHubDevice::android("Pixel_8_API_35", "Pixel_8_API_35"),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui-secret".into(), fake.clone());
    enable_device_support(&svc, false).await;
    let (addr, server) = spawn_router(router_with_state(proxy_state(
        &svc,
        &MediaTicketStore::default(),
        &WebRtcPeerRegistry::new(),
    )))
    .await;
    let client = reqwest::Client::new();
    let url = format!("http://{addr}/api/device/shutdown");
    let err = svc.shutdown_device(None, "R5CT12345AB").await.unwrap_err();
    assert_eq!(err.code, "device_action_unavailable");
    assert_eq!(err.reason, "unsupported");
    let response = client
        .post(&url)
        .header(AUTHORIZATION, "Bearer ui-secret")
        .json(&json!({"deviceId":"R5CT12345AB"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(fake.hub().log().shutdowns.is_empty());
    svc.open(super::DeviceOpenInput {
        thread_id: "external".into(),
        host_id: None,
        device_id: "emulator-5554".into(),
        platform: super::DevicePlatform::Android,
        boot: Some(true),
    })
    .await
    .unwrap();
    let err = svc
        .shutdown_device(None, "emulator-5554")
        .await
        .unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_str()),
        ("device_action_unavailable", "unsupported")
    );
    let err = svc
        .close(super::DeviceCloseInput {
            thread_id: "external".into(),
            host_id: None,
            device_id: Some("emulator-5554".into()),
            shutdown: Some(true),
        })
        .await
        .unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_str()),
        ("device_action_unavailable", "unsupported")
    );
    assert!(fake.hub().log().shutdowns.is_empty());
    let response = client
        .post(&url)
        .header(AUTHORIZATION, "Bearer ui-secret")
        .json(&json!({"deviceId":"emulator-5554"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    svc.open(super::DeviceOpenInput {
        thread_id: "owned".into(),
        host_id: None,
        device_id: "Pixel_8_API_35".into(),
        platform: super::DevicePlatform::Android,
        boot: Some(true),
    })
    .await
    .unwrap();
    svc.shutdown_device(None, "emulator-5556").await.unwrap();
    assert_eq!(
        fake.hub().log().shutdowns,
        vec!["emulator-5554", "emulator-5556"]
    );
    server.abort();
    svc.shutdown_all().await;
}

#[tokio::test]
async fn idle_agent_daemon_reclaimed_after_sessions_close_and_cancelled_on_reopen() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host_and_idle_config(
        tmp.path().to_path_buf(),
        "ui".to_owned(),
        fake.clone(),
        super::DeviceIdleConfig {
            agent_idle_timeout: Duration::from_millis(90),
            hub_idle_timeout: Duration::from_secs(60),
        },
    );
    enable_device_support(&svc, true).await;

    // Open session + acquire agent_target so agent-device daemon starts.
    svc.open(super::DeviceOpenInput {
        thread_id: "thr-idle-1".to_owned(),
        host_id: None,
        device_id: SIM.to_owned(),
        platform: super::DevicePlatform::Ios,
        boot: Some(true),
    })
    .await
    .unwrap();
    let _target = svc
        .agent_target("thr-idle-1", "local", SIM, super::DevicePlatform::Ios, None)
        .await
        .unwrap();
    assert_eq!(fake.agent_starts(), 1);
    assert!(fake.agent_running().await);

    // While a session is open, idle timeout must NOT stop the agent daemon.
    tokio::time::sleep(Duration::from_millis(150)).await;
    svc.reclaim_idle_if_due().await;
    assert_eq!(fake.agent_stops(), 0);
    assert!(fake.agent_running().await);

    // Release thread -> once idle timeout elapses with 0 sessions and 0 pending closes,
    // the background sweeper reclaims the idle agent daemon cleanly.
    svc.release_thread("thr-idle-1").await;
    assert!(
        wait_until_cond(|| fake.agent_stops() == 1).await,
        "idle agent daemon must be reclaimed once no sessions remain"
    );
    assert!(!fake.agent_running().await);
    // Simulator was NOT shut down and hub stays alive.
    assert!(fake.hub().log().shutdowns.is_empty());
    assert_eq!(fake.hub_stops(), 0);

    // Next open + agent_target transparently restarts the agent daemon.
    svc.open(super::DeviceOpenInput {
        thread_id: "thr-idle-2".to_owned(),
        host_id: None,
        device_id: SIM.to_owned(),
        platform: super::DevicePlatform::Ios,
        boot: Some(true),
    })
    .await
    .unwrap();
    let _target2 = svc
        .agent_target("thr-idle-2", "local", SIM, super::DevicePlatform::Ios, None)
        .await
        .unwrap();
    assert_eq!(fake.agent_starts(), 2);
    assert!(fake.agent_running().await);

    svc.shutdown_all().await;
}

#[tokio::test]
async fn idle_hub_protected_by_active_stream_and_reclaimed_without_shutting_down_simulator() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host_and_idle_config(
        tmp.path().to_path_buf(),
        "ui".to_owned(),
        fake.clone(),
        super::DeviceIdleConfig {
            agent_idle_timeout: Duration::from_millis(80),
            hub_idle_timeout: Duration::from_millis(120),
        },
    );
    enable_device_support(&svc, false).await;
    assert_eq!(fake.hub_starts(), 1);

    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;
    let client = super::proxy::build_hub_http_client();
    let base = format!("http://{addr}");
    let ticket = tickets.mint(None).unwrap().ticket;

    // Open an active AVCC stream: its HubLeaseGuard must keep the hub alive past hub_idle_timeout.
    let mut resp = client
        .get(format!(
            "{base}/api/device-hub/vendor/serve-sim/helper/{SIM}/stream.avcc?wsTicket={ticket}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let _first = tokio::time::timeout(Duration::from_secs(2), resp.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    svc.reclaim_idle_if_due().await;
    assert_eq!(
        fake.hub_stops(),
        0,
        "active AVCC stream must protect hub from idle reclamation"
    );

    // Drop the stream -> hub is reclaimed after hub_idle_timeout, simulator stays booted,
    // device support stays enabled, and next list() restarts hub transparently.
    drop(resp);
    assert!(
        wait_until_cond(|| fake.hub_stops() == 1).await,
        "idle hub must be reclaimed once all streams and sessions end"
    );
    assert!(svc.hub_origin().await.is_none());
    assert!(fake.hub().log().shutdowns.is_empty());
    assert!(fake.hub().devices().iter().all(|d| d.booted));
    assert!(svc.is_enabled());
    assert_eq!(svc.state().await.host_status, super::DeviceHostStatus::Idle);

    let restarted = svc.list(false, None).await.unwrap();
    assert_eq!(fake.hub_starts(), 2);
    assert_eq!(restarted.host_status, super::DeviceHostStatus::Ready);

    server.abort();
    svc.shutdown_all().await;
}

#[tokio::test]
async fn release_thread_if_rechecks_still_applies_under_lock() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, false).await;

    svc.open(super::DeviceOpenInput {
        thread_id: "thr-recheck".to_owned(),
        host_id: None,
        device_id: SIM.to_owned(),
        platform: super::DevicePlatform::Ios,
        boot: Some(true),
    })
    .await
    .unwrap();
    assert_eq!(svc.sessions_for_thread("thr-recheck").await.len(), 1);

    // When `still_applies` returns false (e.g. thread un-settled while waiting on lock),
    // the thread's device sessions must remain intact.
    svc.release_thread_if("thr-recheck", || false).await;
    assert_eq!(svc.sessions_for_thread("thr-recheck").await.len(), 1);

    // When `still_applies` returns true, the thread's device sessions are released.
    svc.release_thread_if("thr-recheck", || true).await;
    assert!(svc.sessions_for_thread("thr-recheck").await.is_empty());

    svc.shutdown_all().await;
}

/// Deterministic P1 concurrency proof on a single-threaded (`current_thread`) runtime: once idle
/// reclamation claims hub stop (with no prior watch subscribers), a concurrent `open()` genuinely
/// yields on `watch::Receiver::wait_for` until `stop_hub()` completes (never spinning/starving)
/// and then restarts the hub cleanly instead of having its hub killed mid-flight.
#[tokio::test(flavor = "current_thread")]
async fn idle_hub_stop_serializes_concurrent_open_without_killing_active_hub() {
    use tokio::sync::{Notify, oneshot};

    struct GatedStopHost {
        inner: Arc<FakeDeviceHost>,
        stop_entered: std::sync::Mutex<Option<oneshot::Sender<()>>>,
        allow_stop_finish: Arc<Notify>,
    }

    #[async_trait::async_trait]
    impl super::host::DeviceHost for GatedStopHost {
        fn http(&self) -> &reqwest::Client {
            self.inner.http()
        }
        fn diagnostics(&self) -> super::DeviceHostDiagnostics {
            self.inner.diagnostics()
        }
        fn platform_availability(
            &self,
            platform: super::DevicePlatform,
        ) -> super::DevicePlatformAvailability {
            self.inner.platform_availability(platform)
        }
        async fn summary(&self) -> super::DeviceHostSummary {
            self.inner.summary().await
        }
        async fn hub_origin(&self) -> Option<String> {
            self.inner.hub_origin().await
        }
        async fn ensure_ready(
            &self,
            on_phase: super::host::HostPhaseFn<'_>,
        ) -> Result<super::local_host::LocalHostReady, super::DeviceError> {
            self.inner.ensure_ready(on_phase).await
        }
        async fn ensure_agent_ready(
            &self,
            on_phase: super::host::HostPhaseFn<'_>,
        ) -> Result<super::local_host::LocalHostAgentReady, super::DeviceError> {
            self.inner.ensure_agent_ready(on_phase).await
        }
        async fn current_agent_endpoint(&self) -> Option<super::local_host::AgentDaemonEndpoint> {
            self.inner.current_agent_endpoint().await
        }
        async fn stop_hub(&self) {
            let tx = self
                .stop_entered
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take();
            if let Some(tx) = tx {
                let _ = tx.send(());
                self.allow_stop_finish.notified().await;
            }
            self.inner.stop_hub().await;
        }
        async fn stop_agent(&self) {
            self.inner.stop_agent().await;
        }
        async fn shutdown(&self) {
            self.inner.shutdown().await;
        }
        async fn install_tool(
            &self,
            tool: super::toolchain::DeviceToolKind,
        ) -> Result<(), super::DeviceError> {
            self.inner.install_tool(tool).await
        }
        async fn close_agent_session(
            &self,
            target: &super::agent::AgentSessionTarget,
            authority: Option<&super::local_host::AgentDaemonEndpoint>,
            issued_config: Option<&std::path::Path>,
        ) -> Result<super::agent::AgentCloseResult, super::DeviceError> {
            self.inner
                .close_agent_session(target, authority, issued_config)
                .await
        }
    }

    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let (entered_tx, entered_rx) = oneshot::channel();
    let allow_stop_finish = Arc::new(Notify::new());
    let gated = Arc::new(GatedStopHost {
        inner: fake.clone(),
        stop_entered: std::sync::Mutex::new(Some(entered_tx)),
        allow_stop_finish: allow_stop_finish.clone(),
    });
    let tmp = tempfile::tempdir().unwrap();
    // Long sweeper timeout so we drive reclaim_idle_if_due deterministically after a tiny wait.
    let svc = DeviceService::with_host_and_idle_config(
        tmp.path().to_path_buf(),
        "ui".to_owned(),
        gated,
        super::DeviceIdleConfig {
            agent_idle_timeout: Duration::from_secs(60),
            hub_idle_timeout: Duration::from_millis(20),
        },
    );
    enable_device_support(&svc, false).await;
    assert_eq!(fake.hub_starts(), 1);

    // Wait past hub_idle_timeout until reclamation deterministically enters stop_hub() and pauses.
    tokio::time::timeout(Duration::from_secs(3), entered_rx)
        .await
        .expect("reclaim must enter stop_hub")
        .unwrap();

    // Start a concurrent `open()` while stop_hub() is mid-flight: it MUST wait on the stop claim
    // rather than racing against the dying hub.
    let svc_for_open = svc.clone();
    let open_task = tokio::spawn(async move {
        svc_for_open
            .open(super::DeviceOpenInput {
                thread_id: "thr-race".to_owned(),
                host_id: None,
                device_id: SIM.to_owned(),
                platform: super::DevicePlatform::Ios,
                boot: Some(true),
            })
            .await
    });
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(
        !open_task.is_finished(),
        "concurrent open must wait while hub stop claim is held"
    );

    // Release stop_hub(): stop finishes cleanly, then open() acquires a fresh lease, restarts
    // the hub, and succeeds with the simulator session open.
    allow_stop_finish.notify_one();
    let session = tokio::time::timeout(Duration::from_secs(5), open_task)
        .await
        .expect("open must complete once stop finishes")
        .unwrap()
        .expect("open must succeed after hub stop completes");
    assert_eq!(session.device_id, SIM);
    assert_eq!(fake.hub_stops(), 1);
    assert_eq!(fake.hub_starts(), 2);
    assert!(svc.hub_origin().await.is_some());

    svc.shutdown_all().await;
}

#[tokio::test]
async fn device_pause_and_resume_routes_enforce_auth_origin_and_toggle_simulator_pause() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "ui-token".to_owned());
    {
        let mut guard = svc.inner.lock().unwrap();
        guard.state.devices.push(super::DeviceSummary {
            host_id: super::LOCAL_DEVICE_HOST_ID.into(),
            id: SIM.into(),
            platform: super::DevicePlatform::Ios,
            name: "iPhone 18 Sim".into(),
            version: "iOS 27.0".into(),
            booted: true,
            physical: false,
            transport: None,
            paused: None,
            allow_control: None,
            locked: None,
            wait_auth: None,
        });
        guard.state.sessions.push(super::DeviceSession {
            thread_id: "thr-sim".into(),
            host_id: super::LOCAL_DEVICE_HOST_ID.into(),
            device_id: SIM.into(),
            platform: super::DevicePlatform::Ios,
            opened_at: "2026-12-07T00:00:00Z".into(),
        });
    }
    let state = proxy_state(
        &svc,
        &MediaTicketStore::default(),
        &WebRtcPeerRegistry::new(),
    );
    let (addr, server) = spawn_router(router_with_state(state)).await;
    let client = reqwest::Client::new();

    for path in ["pause", "resume"] {
        let unauth = client
            .post(format!("http://{addr}/api/device/{path}"))
            .body(format!(r#"{{"deviceId":"{SIM}"}}"#))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let bad_origin = client
            .post(format!("http://{addr}/api/device/{path}"))
            .bearer_auth("ui-token")
            .header(axum::http::header::ORIGIN, "https://evil.example")
            .body(format!(r#"{{"deviceId":"{SIM}"}}"#))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

        let empty_id = client
            .post(format!("http://{addr}/api/device/{path}"))
            .bearer_auth("ui-token")
            .body(r#"{"deviceId":"  "}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(empty_id.status(), StatusCode::BAD_REQUEST);

        let unknown = client
            .post(format!("http://{addr}/api/device/{path}"))
            .bearer_auth("ui-token")
            .body(r#"{"deviceId":"NOPE-1"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    }

    let pause_resp = client
        .post(format!("http://{addr}/api/device/pause"))
        .bearer_auth("ui-token")
        .header(axum::http::header::ORIGIN, "goat2://app")
        .body(format!(r#"{{"hostId":"local","deviceId":"{SIM}"}}"#))
        .send()
        .await
        .unwrap();
    assert_eq!(pause_resp.status(), StatusCode::OK);
    let paused_state: super::DeviceServiceState = pause_resp.json().await.unwrap();
    assert_eq!(paused_state.sessions.len(), 1);
    assert_eq!(paused_state.devices[0].paused, Some(true));

    let resume_resp = client
        .post(format!("http://{addr}/api/device/resume"))
        .bearer_auth("ui-token")
        .header(axum::http::header::ORIGIN, "goat2://app")
        .body(format!(r#"{{"hostId":"local","deviceId":"{SIM}"}}"#))
        .send()
        .await
        .unwrap();
    assert_eq!(resume_resp.status(), StatusCode::OK);
    let resumed_state: super::DeviceServiceState = resume_resp.json().await.unwrap();
    assert_eq!(resumed_state.sessions.len(), 1);
    assert_eq!(resumed_state.devices[0].paused, None);

    server.abort();
    svc.shutdown_all().await;
}

/// AND-09: `device.close(shutdown: true)` must flush `agent-device close` (restoring Android
/// test IME cleanly) BEFORE calling hub `shutdown_device` to kill the emulator.
#[tokio::test]
async fn close_with_shutdown_flushes_agent_session_before_killing_emulator() {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct OrderingHost {
        inner: Arc<FakeDeviceHost>,
        saw_close_before_shutdown: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl super::host::DeviceHost for OrderingHost {
        fn http(&self) -> &reqwest::Client {
            self.inner.http()
        }
        fn diagnostics(&self) -> super::DeviceHostDiagnostics {
            self.inner.diagnostics()
        }
        fn platform_availability(
            &self,
            platform: super::DevicePlatform,
        ) -> super::DevicePlatformAvailability {
            self.inner.platform_availability(platform)
        }
        async fn summary(&self) -> super::DeviceHostSummary {
            self.inner.summary().await
        }
        async fn hub_origin(&self) -> Option<String> {
            self.inner.hub_origin().await
        }
        async fn ensure_ready(
            &self,
            on_phase: super::host::HostPhaseFn<'_>,
        ) -> Result<super::local_host::LocalHostReady, super::DeviceError> {
            self.inner.ensure_ready(on_phase).await
        }
        async fn ensure_agent_ready(
            &self,
            on_phase: super::host::HostPhaseFn<'_>,
        ) -> Result<super::local_host::LocalHostAgentReady, super::DeviceError> {
            self.inner.ensure_agent_ready(on_phase).await
        }
        async fn current_agent_endpoint(&self) -> Option<super::local_host::AgentDaemonEndpoint> {
            self.inner.current_agent_endpoint().await
        }
        async fn stop_hub(&self) {
            self.inner.stop_hub().await
        }
        async fn stop_agent(&self) {
            self.inner.stop_agent().await
        }
        async fn shutdown(&self) {
            self.inner.shutdown().await
        }
        async fn install_tool(
            &self,
            tool: super::toolchain::DeviceToolKind,
        ) -> Result<(), super::DeviceError> {
            self.inner.install_tool(tool).await
        }
        async fn close_agent_session(
            &self,
            target: &super::agent::AgentSessionTarget,
            authority: Option<&super::local_host::AgentDaemonEndpoint>,
            issued_config: Option<&std::path::Path>,
        ) -> Result<super::agent::AgentCloseResult, super::DeviceError> {
            if self.inner.hub().log().shutdowns.is_empty() {
                self.saw_close_before_shutdown.store(true, Ordering::SeqCst);
            }
            self.inner
                .close_agent_session(target, authority, issued_config)
                .await
        }
    }

    let fake = FakeDeviceHost::with_android(vec![FakeHubDevice::android(
        "Pixel_8_API_35",
        "Pixel_8_API_35",
    )]);
    let saw_close_before_shutdown = Arc::new(AtomicBool::new(false));
    let host: Arc<dyn super::host::DeviceHost> = Arc::new(OrderingHost {
        inner: fake.clone(),
        saw_close_before_shutdown: Arc::clone(&saw_close_before_shutdown),
    });
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), host);
    enable_device_support(&svc, true).await;

    svc.open(super::DeviceOpenInput {
        thread_id: "t-and09".into(),
        host_id: None,
        device_id: "Pixel_8_API_35".into(),
        platform: super::DevicePlatform::Android,
        boot: Some(true),
    })
    .await
    .unwrap();
    let _target = svc
        .agent_target(
            "t-and09",
            "local",
            "emulator-5556",
            super::DevicePlatform::Android,
            Some("proj-and09"),
        )
        .await
        .unwrap();

    svc.close(super::DeviceCloseInput {
        thread_id: "t-and09".into(),
        host_id: None,
        device_id: Some("emulator-5556".into()),
        shutdown: Some(true),
    })
    .await
    .unwrap();

    assert!(
        saw_close_before_shutdown.load(Ordering::SeqCst),
        "agent-device close MUST flush while the Android emulator is still running (AND-09)"
    );
    assert_eq!(fake.hub().log().shutdowns, vec!["emulator-5556"]);
    svc.shutdown_all().await;
}
