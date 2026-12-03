//! Unit & integration tests for `device::proxy` and `device::mjpeg`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::WebSocketUpgrade;
use axum::extract::ws::Message as AxumWsMsg;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_ORIGIN, AUTHORIZATION, CACHE_CONTROL, COOKIE, ORIGIN,
};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message as TungMsg;

use crate::http_guard::{HttpGuard, HttpGuardConfig};

use super::mjpeg::{
    MAX_PEERS_PER_SESSION, MjpegPartTracker, SIGNAL_MAX_BYTES, WebRtcPeerRegistry,
    repeat_still_frame_channel,
};
use super::proxy::{MediaTicketStore, MintedMediaTicket, ProxyState, router_with_state};
use super::{DevicePlatform, DeviceService, DeviceSummary};

fn test_guard() -> HttpGuard {
    HttpGuard::new(HttpGuardConfig::base(None, true))
}

async fn spawn_router(app: Router) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, handle)
}

fn minimal_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"IEND");
    out.extend_from_slice(&0u32.to_be_bytes());
    out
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

    // Expired ticket rejected.
    assert!(
        store
            .verify_at(
                &minted.ticket,
                Some("goat2://app"),
                true,
                t0 + Duration::from_secs(601)
            )
            .is_none()
    );
    assert!(*auth1.stop_rx.borrow());

    // Explicit revocation signals stop_rx immediately.
    let minted2 = store.mint_at(None, t0).unwrap();
    let auth3 = store.verify_at(&minted2.ticket, None, true, t0).unwrap();
    assert!(store.revoke(&minted2.ticket));
    assert!(*auth3.stop_rx.borrow());
    assert!(store.verify_at(&minted2.ticket, None, true, t0).is_none());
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
    let close_hits = Arc::new(AtomicUsize::new(0));
    let close_hits_clone = close_hits.clone();
    let png = minimal_png(64, 128);
    let png_clone = png.clone();

    let upstream_app = Router::new()
        .route(
            "/api/devices",
            get(|headers: HeaderMap, uri: axum::http::Uri| async move {
                let has_cookie = headers.contains_key(COOKIE);
                let has_auth = headers.contains_key(AUTHORIZATION);
                let query = uri.query().unwrap_or("").to_owned();
                axum::Json(json!({
                    "hasCookie": has_cookie,
                    "hasAuth": has_auth,
                    "query": query
                }))
            }),
        )
        .route(
            "/vendor/serve-sim/api/screenshot",
            post(move || {
                let bytes = png_clone.clone();
                async move { (StatusCode::OK, bytes) }
            }),
        )
        .route(
            "/vendor/serve-sim/helper/SIM-1/webrtc/offer",
            post(|| async { axum::Json(json!({ "sdp": "answer" })) }),
        )
        .route(
            "/vendor/serve-sim/helper/SIM-1/webrtc/close",
            post(move || {
                let hits = close_hits_clone.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    StatusCode::OK
                }
            }),
        )
        .route(
            "/vendor/serve-sim/helper/ws",
            get(|ws: WebSocketUpgrade| async move {
                ws.on_upgrade(|mut sock| async move {
                    while let Some(Ok(msg)) = sock.recv().await {
                        match msg {
                            AxumWsMsg::Text(t) => {
                                let _ =
                                    sock.send(AxumWsMsg::Text(format!("echo:{t}").into())).await;
                            }
                            AxumWsMsg::Binary(b) => {
                                let _ = sock.send(AxumWsMsg::Binary(b)).await;
                            }
                            AxumWsMsg::Close(_) => break,
                            _ => {}
                        }
                    }
                })
            }),
        );

    let (up_addr, up_server) = spawn_router(upstream_app).await;
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "ui-secret".to_owned());
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let state = ProxyState {
        service: svc.clone(),
        http_guard: test_guard(),
        tickets: tickets.clone(),
        peers: peers.clone(),
        http: reqwest::Client::new(),
    };
    let (addr, server) = spawn_router(router_with_state(state)).await;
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

    // Wire test hub origin + device.
    svc.set_test_hub_origin(
        Some(format!("http://{up_addr}")),
        vec![DeviceSummary {
            host_id: "local".to_owned(),
            id: "SIM-1".to_owned(),
            platform: DevicePlatform::Ios,
            name: "iPhone 16".to_owned(),
            version: "iOS 26.0".to_owned(),
            booted: true,
            physical: false,
        }],
    )
    .await;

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
    assert_eq!(body["hasCookie"], false);
    assert_eq!(body["hasAuth"], false);
    assert_eq!(body["query"], "foo=bar");

    // Screenshot interception returns PNG with no-store, no-transform.
    let shot = client
        .get(format!(
            "{base}/api/device-hub/vendor/serve-sim/api/screenshot?device=SIM-1&wsTicket={}",
            minted.ticket
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(shot.status(), StatusCode::OK);
    assert_eq!(shot.bytes().await.unwrap().as_ref(), png.as_slice());

    // WebRTC body > 64 KiB -> 413 Payload Too Large.
    let huge = "x".repeat(SIGNAL_MAX_BYTES + 16);
    let r413 = client
        .post(format!(
            "{base}/api/device-hub/vendor/serve-sim/helper/SIM-1/webrtc/offer?wsTicket={}",
            minted.ticket
        ))
        .body(huge)
        .send()
        .await
        .unwrap();
    assert_eq!(r413.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // WebRTC max 16 peers -> 17th offer returns 429 Too Many Requests.
    for i in 0..MAX_PEERS_PER_SESSION {
        let ok = client
            .post(format!(
                "{base}/api/device-hub/vendor/serve-sim/helper/SIM-1/webrtc/offer?wsTicket={}",
                minted.ticket
            ))
            .json(&json!({ "sessionId": format!("peer-{i}") }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
    }
    let r429 = client
        .post(format!(
            "{base}/api/device-hub/vendor/serve-sim/helper/SIM-1/webrtc/offer?wsTicket={}",
            minted.ticket
        ))
        .json(&json!({ "sessionId": "peer-overflow" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r429.status(), StatusCode::TOO_MANY_REQUESTS);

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

    // Revoking ticket triggers upstream /webrtc/close cleanup and frees slots.
    let ticket_owner = tickets.verify(&minted.ticket, None, false).unwrap().owner;
    assert_eq!(peers.active_slots(&ticket_owner), MAX_PEERS_PER_SESSION);
    assert!(tickets.revoke(&minted.ticket));
    let deadline = Instant::now() + Duration::from_secs(3);
    while (close_hits.load(Ordering::SeqCst) < MAX_PEERS_PER_SESSION
        || peers.active_slots(&ticket_owner) > 0)
        && Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(close_hits.load(Ordering::SeqCst), MAX_PEERS_PER_SESSION);
    assert_eq!(peers.active_slots(&ticket_owner), 0);

    server.abort();
    up_server.abort();
}
