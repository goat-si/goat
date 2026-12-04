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
        service: svc.clone(),
        http_guard: test_guard(),
        tickets: tickets.clone(),
        peers: peers.clone(),
        http: reqwest::Client::new(),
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
    tracker.feed(&part[..12]);
    assert!(!tracker.has_still());
    tracker.feed(&part[12..]);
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
        service: svc.clone(),
        http_guard: test_guard(),
        tickets: tickets.clone(),
        peers: WebRtcPeerRegistry::new(),
        http: reqwest::Client::new(),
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
