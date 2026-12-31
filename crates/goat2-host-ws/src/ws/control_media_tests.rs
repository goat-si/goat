use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    LiveAccessMode, ProjectCloneSnapshot, RemoteLiveAccess, ScreenCallMeta, ScreenRunStatus,
    ScreenTargetLabel, ThreadId,
};
use goat2_host_kit::live_access::LiveAccessFence;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as TungMsg;

use super::*;
use crate::screen::app_port::AppImage;
use crate::screen::proof_recorder::{ChapteredProofRecorder, RecordScreenRunProof};
use crate::ws::control_proofs;

struct TestControlMediaHost {
    token: String,
    store: Arc<dyn crate::store::ThreadStore>,
    desktop_hub: Arc<crate::cua::live_frames::LiveFramesHub>,
    live_access: LiveAccessFence,
    cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
    thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
    projects_tx: tokio::sync::watch::Sender<Vec<goat2_contracts::Project>>,
    clones_tx: tokio::sync::watch::Sender<Vec<ProjectCloneSnapshot>>,
    settings_tx: tokio::sync::watch::Sender<goat2_contracts::HostSettings>,
    attention_tx: tokio::sync::watch::Sender<u64>,
    status_tx: tokio::sync::watch::Sender<u64>,
}

impl TestControlMediaHost {
    fn create(
        dir: &std::path::Path,
        token: &str,
        desktop_hub: Arc<crate::cua::live_frames::LiveFramesHub>,
        live_access: LiveAccessFence,
    ) -> Arc<dyn WsHost> {
        let (store, _report) =
            crate::store::LaneAStore::open_unsynced(&dir.join("store")).expect("open test store");
        let store = Arc::new(store);
        Arc::new(Self {
            token: token.to_owned(),
            store,
            desktop_hub,
            live_access,
            cards_tx: tokio::sync::broadcast::channel(8).0,
            thread_tx: tokio::sync::broadcast::channel(8).0,
            projects_tx: tokio::sync::watch::channel(Vec::new()).0,
            clones_tx: tokio::sync::watch::channel(Vec::new()).0,
            settings_tx: tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).0,
            attention_tx: tokio::sync::watch::channel(0).0,
            status_tx: tokio::sync::watch::channel(0).0,
        })
    }
}

#[async_trait]
impl WsHost for TestControlMediaHost {
    fn ui_token(&self) -> String {
        self.token.clone()
    }

    fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
        Arc::clone(&self.store)
    }

    fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
        Vec::new()
    }

    fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<crate::api::CardUpdate> {
        self.cards_tx.subscribe()
    }

    fn watch_thread(
        &self,
        _: &ThreadId,
    ) -> (
        tokio::sync::broadcast::Receiver<crate::api::ThreadLive>,
        Vec<crate::api::StreamingItem>,
    ) {
        (self.thread_tx.subscribe(), Vec::new())
    }

    crate::no_running_items!();

    async fn command(
        &self,
        _: goat2_contracts::ClientFrame,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        Ok(goat2_contracts::CommandValue::default())
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(self.projects_tx.subscribe())
    }

    fn watch_project_clones(&self) -> tokio::sync::watch::Receiver<Vec<ProjectCloneSnapshot>> {
        self.clones_tx.subscribe()
    }

    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        self.settings_tx.subscribe()
    }

    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        self.attention_tx.subscribe()
    }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        self.status_tx.subscribe()
    }

    fn preview_frames(&self) -> Option<Arc<crate::cua::live_frames::LiveFramesHub>> {
        Some(Arc::clone(&self.desktop_hub))
    }

    fn live_access(&self) -> Option<LiveAccessFence> {
        Some(self.live_access.clone())
    }
}

fn build_desktop_hub() -> Arc<crate::cua::live_frames::LiveFramesHub> {
    let signal = crate::cua::live_frames::LiveStateSignal::new();
    crate::cua::live_frames::FakeE2eFrameSource::build_hub(
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
        signal,
    )
}

async fn spawn_test_router(router: Router) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (addr, handle)
}

#[tokio::test]
async fn ticket_auth_401_phone_refusal_binary_streaming_and_4401_revocation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let desktop_hub = build_desktop_hub();
    let fence = LiveAccessFence::new(RemoteLiveAccess::default());
    let host = TestControlMediaHost::create(dir.path(), "secret-ui-token", desktop_hub, fence);
    let guard = HttpGuard::for_server(0);
    let app = router(
        Arc::clone(&host),
        dir.path().to_path_buf(),
        "secret-ui-token".to_owned(),
        guard,
    );
    let (addr, server_handle) = spawn_test_router(app).await;
    let http = reqwest::Client::new();

    // 1. Missing bearer token -> 401 Unauthorized.
    let unauth = http
        .post(format!("http://{addr}{CONTROL_MEDIA_TICKET_PATH}"))
        .json(&json!({"surface": "desktop", "threadId": "thr_media_1"}))
        .send()
        .await
        .expect("unauth request");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauth
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    // 2. Binding Condition A: Phone surface (`surface = "phone"`) MUST be refused fail-closed (403).
    let phone_resp = http
        .post(format!("http://{addr}{CONTROL_MEDIA_TICKET_PATH}"))
        .bearer_auth("secret-ui-token")
        .json(&json!({"surface": "phone", "threadId": "thr_media_1"}))
        .send()
        .await
        .expect("phone ticket request");
    assert_eq!(phone_resp.status(), StatusCode::FORBIDDEN);
    let phone_body: Value = phone_resp.json().await.expect("phone error json");
    assert_eq!(phone_body["error"], "not_allowed");

    // 3. Invalid ticket on WS upgrade -> 401 (client refreshes ticket).
    let bad_ws = tokio_tungstenite::connect_async(format!(
        "ws://{addr}{CONTROL_MEDIA_WS_PATH}?ticket=not-a-valid-ticket"
    ))
    .await;
    match bad_ws {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected HTTP 401 for bad ticket, got {other:?}"),
    }

    // 4. Valid ticket mint -> single-use WS upgrade -> receives valid 17-byte binary frame!
    let minted_resp = http
        .post(format!("http://{addr}{CONTROL_MEDIA_TICKET_PATH}"))
        .bearer_auth("secret-ui-token")
        .json(&json!({"surface": "desktop", "threadId": "thr_media_1"}))
        .send()
        .await
        .expect("mint ticket");
    assert_eq!(minted_resp.status(), StatusCode::OK);
    let minted: Value = minted_resp.json().await.expect("minted json");
    let ticket = minted["ticket"].as_str().expect("ticket str").to_owned();
    let session_id = minted["sessionId"]
        .as_str()
        .expect("sessionId str")
        .to_owned();

    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://{addr}{CONTROL_MEDIA_WS_PATH}?ticket={ticket}&surface=desktop&threadId=thr_media_1"
    ))
    .await
    .expect("ws upgrade");

    // Reusing the single-use ticket must immediately return 401.
    let replay_ws = tokio_tungstenite::connect_async(format!(
        "ws://{addr}{CONTROL_MEDIA_WS_PATH}?ticket={ticket}"
    ))
    .await;
    match replay_ws {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected HTTP 401 on ticket replay, got {other:?}"),
    }

    // Receive first binary media frame on `/ws/control/media` (zero JSON `/ws` frames!).
    let first_bin = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(msg)) = ws.next().await {
            if let TungMsg::Binary(bytes) = msg {
                let env = ControlMediaFrameEnvelope::decode(&bytes).expect("17-byte envelope");
                if env.is_media_pixels() {
                    return env;
                }
            }
        }
        panic!("ws ended before receiving binary media frame");
    })
    .await
    .expect("timed out waiting for binary frame");
    assert_eq!(first_bin.surface, ControlMediaSurface::Desktop);
    assert_eq!(first_bin.codec, ControlMediaCodec::Jpeg);
    assert!(first_bin.width > 0 && first_bin.height > 0);
    assert!(!first_bin.payload.is_empty());

    // Binding Condition A: sending a Phone input frame on `/ws/control/media` is refused `not_allowed`.
    ws.send(TungMsg::Text(
        json!({
            "type": "input",
            "surface": "phone",
            "event": { "kind": "text", "text": "hi" }
        })
        .to_string()
        .into(),
    ))
    .await
    .expect("send phone input");

    let phone_refusal = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(msg)) = ws.next().await {
            if let TungMsg::Text(txt) = msg {
                let v: Value = serde_json::from_str(txt.as_str()).expect("json");
                if v["code"] == "not_allowed" {
                    return v;
                }
            }
        }
        panic!("ws closed without phone refusal");
    })
    .await
    .expect("timed out waiting for phone refusal");
    assert_eq!(phone_refusal["reason"], "phone_surface_refused");

    // Also prove numeric `surface: 2` is refused fail-closed.
    ws.send(TungMsg::Text(
        json!({
            "type": "input",
            "surface": 2,
            "event": { "kind": "tap", "x": 10, "y": 20 }
        })
        .to_string()
        .into(),
    ))
    .await
    .expect("send numeric phone input");

    let numeric_phone_refusal = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(msg)) = ws.next().await {
            if let TungMsg::Text(txt) = msg {
                let v: Value = serde_json::from_str(txt.as_str()).expect("json");
                if v["code"] == "not_allowed" {
                    return v;
                }
            }
        }
        panic!("ws closed without numeric phone refusal");
    })
    .await
    .expect("timed out waiting for numeric phone refusal");
    assert_eq!(numeric_phone_refusal["reason"], "phone_surface_refused");

    // 4b. Non-private Unavailable (e.g. WindowGone) forwards exact camelCase reason and resets viewport,
    // and sticky `carry_private` emits PrivateWipe even if replacement frame decode fails.
    let mut dummy_cadence = AdaptiveCadence::new();
    let mut dummy_seq = 10u32;
    let mut dummy_vp = Some((1280u32, 720u32));
    let test_queue = DualMediaQueue::new(ControlMediaSurface::Browser);
    forward_preview_event(
        &test_queue,
        &mut dummy_cadence,
        &mut dummy_seq,
        &mut dummy_vp,
        Instant::now(),
        ControlMediaSurface::Browser,
        PreviewFrameEvent::Unavailable {
            reason: goat2_contracts::PreviewFrameNoPicture::WindowGone,
        },
        1,
        false,
    );
    assert!(dummy_vp.is_none());
    let next_unavail = test_queue.next_item().await;
    assert!(matches!(
        next_unavail,
        Some(OutboundMediaItem::Signal(ControlSignal::Unavailable { ref reason, .. }))
            if reason == "windowGone"
    ));

    use PreviewFrameMime::{ImageJpeg, ImageWebp};
    let (jpeg, webp) = (ControlMediaCodec::Jpeg, ControlMediaCodec::Webp);
    for (mime, data, codec) in [
        (ImageWebp, "UklGRg==", Some(webp)),
        (ImageJpeg, "/9j/2Q==", Some(jpeg)),
        (ImageJpeg, "!!!not-valid-base64!!!", None),
    ] {
        let mut viewport = Some((1440, 900));
        let event = PreviewFrameEvent::Frame {
            seq: 11,
            width: 800,
            height: 600,
            viewport_width: Some(1440),
            viewport_height: Some(900),
            mime,
            data: data.to_owned(),
            captured_at: None,
            age_ms: None,
            cursor: None,
            cursor_state: None,
            window_id: None,
        };
        forward_preview_event(
            &test_queue,
            &mut dummy_cadence,
            &mut dummy_seq,
            &mut viewport,
            Instant::now(),
            ControlMediaSurface::Browser,
            event,
            1,
            codec.is_none(),
        );
        match (test_queue.next_item().await, codec) {
            (Some(OutboundMediaItem::BinaryFrame { bytes, .. }), Some(codec)) => {
                assert_eq!(bytes[2], codec.as_u8());
            }
            (Some(OutboundMediaItem::Signal(ControlSignal::PrivateWipe { .. })), None) => {}
            (other, _) => panic!("{mime:?}: {other:?}"),
        }
    }

    // 5. Instant revocation via POST /api/control/media/revoke -> forced CloseFrame 4401!
    let rev_resp = http
        .post(format!("http://{addr}{CONTROL_MEDIA_REVOKE_PATH}"))
        .bearer_auth("secret-ui-token")
        .json(&json!({"sessionId": session_id, "reason": "session_revoked"}))
        .send()
        .await
        .expect("revoke request");
    assert_eq!(rev_resp.status(), StatusCode::OK);
    let rev_json: Value = rev_resp.json().await.expect("revoke json");
    assert_eq!(rev_json["revoked"], 1);

    let close_code = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(msg)) = ws.next().await {
            if let TungMsg::Close(Some(frame)) = msg {
                return u16::from(frame.code);
            }
        }
        panic!("ws closed without explicit 4401 CloseFrame");
    })
    .await
    .expect("timed out waiting for 4401 close");
    assert_eq!(close_code, CONTROL_MEDIA_CLOSE_REVOKED);

    server_handle.abort();
}

#[tokio::test]
async fn revocation_between_slot_pop_and_sink_send_leaks_zero_pixel_frames_and_closes_4401() {
    let dir = tempfile::tempdir().expect("tempdir");
    let desktop_hub = build_desktop_hub();
    let remote_state = RemoteLiveAccess {
        desktop: LiveAccessMode::Control,
        ..RemoteLiveAccess::default()
    };
    let fence = LiveAccessFence::new(remote_state);
    let host = TestControlMediaHost::create(dir.path(), "race-token", desktop_hub, fence.clone());

    // Deterministic hook: fires synchronously RIGHT after popping a binary frame from DualMediaQueue
    // and BEFORE `sink.send(...)`, lowering remote live access to Off!
    let fired = Arc::new(AtomicBool::new(false));
    let hook_fired = Arc::clone(&fired);
    let hook_fence = fence.clone();
    let mut state = ControlMediaState::new(
        Arc::clone(&host),
        dir.path().to_path_buf(),
        "race-token".to_owned(),
        HttpGuard::for_server(0),
    );
    state.before_binary_send = Some(Arc::new(move || {
        if !hook_fired.swap(true, Ordering::SeqCst) {
            let off = RemoteLiveAccess {
                desktop: LiveAccessMode::Off,
                ..RemoteLiveAccess::default()
            };
            hook_fence.set(off);
        }
    }));

    let (addr, server_handle) = spawn_test_router(build_router(state)).await;
    let http = reqwest::Client::new();
    let minted: Value = http
        .post(format!("http://{addr}{CONTROL_MEDIA_TICKET_PATH}"))
        .bearer_auth("race-token")
        .json(&json!({"surface": "desktop", "threadId": "thr_race_1", "isRemote": true}))
        .send()
        .await
        .expect("mint")
        .json()
        .await
        .expect("json");
    let ticket = minted["ticket"].as_str().expect("ticket");

    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://{addr}{CONTROL_MEDIA_WS_PATH}?ticket={ticket}"
    ))
    .await
    .expect("ws upgrade");

    let mut leaked_pixels = 0usize;
    let close_code = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(msg)) = ws.next().await {
            match msg {
                TungMsg::Binary(bytes) => {
                    if let Ok(env) = ControlMediaFrameEnvelope::decode(&bytes)
                        && env.is_media_pixels()
                    {
                        leaked_pixels += 1;
                    }
                }
                TungMsg::Close(Some(frame)) => return u16::from(frame.code),
                _ => {}
            }
        }
        panic!("ws closed without 4401");
    })
    .await
    .expect("timed out waiting for 4401");

    assert!(fired.load(Ordering::SeqCst), "pre-send revocation hook ran");
    assert_eq!(
        leaked_pixels, 0,
        "zero pixel frames may leak after revocation"
    );
    assert_eq!(close_code, CONTROL_MEDIA_CLOSE_REVOKED);
    server_handle.abort();
}

#[tokio::test]
async fn control_proofs_http_enforces_auth_nostore_and_per_thread_frame_membership() {
    let recorder = Arc::new(ChapteredProofRecorder::new());
    let calls = vec![ScreenCallMeta {
        method: "tab.click".to_owned(),
        verb: "click".to_owned(),
        subject: Some(ScreenTargetLabel {
            kind: "tab".to_owned(),
            label: "docs.example".to_owned(),
            bundle_id: None,
            tab_id: None,
            icon_hash: None,
            extra: Default::default(),
        }),
        shortcut: None,
        outcome: "confirmed".to_owned(),
        error_code: None,
        duration_ms: 19,
    }];
    let rec = recorder
        .record_screen_run(RecordScreenRunProof {
            thread_id: "thr_proof_a",
            cell_id: "cell_p1",
            title: Some("Inspect docs"),
            status: &ScreenRunStatus::Completed,
            total_duration_ms: 55,
            calls: &calls,
            targets: &[],
            images: &[AppImage {
                image_ref: "img_1".to_owned(),
                mime_type: "image/jpeg",
                bytes: vec![0xFF, 0xD8, 0xAA, 0xBB, 0xFF, 0xD9],
            }],
            secret_fill: false,
            private_surface_hit: false,
        })
        .expect("record proof");
    let frame_ref = rec.chapters[0].frame_ref.clone().expect("frame_ref");

    let app = control_proofs::router_with_recorder(
        recorder,
        "proof-token".to_owned(),
        HttpGuard::for_server(0),
    );
    let (addr, server_handle) = spawn_test_router(app).await;
    let http = reqwest::Client::new();

    // Unauthenticated list -> 401 + no-store.
    let unauth = http
        .get(format!("http://{addr}/api/control/proofs/thr_proof_a"))
        .send()
        .await
        .expect("unauth");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauth
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    // Authenticated list -> 200 + compact proof timeline.
    let list_resp = http
        .get(format!("http://{addr}/api/control/proofs/thr_proof_a"))
        .bearer_auth("proof-token")
        .send()
        .await
        .expect("list");
    assert_eq!(list_resp.status(), StatusCode::OK);
    assert_eq!(
        list_resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let list_json: Value = list_resp.json().await.expect("list json");
    assert_eq!(list_json["proofs"].as_array().map(Vec::len), Some(1));

    // Owner thread frame fetch -> 200 image/jpeg + no-store.
    let frame_resp = http
        .get(format!(
            "http://{addr}/api/control/proofs/thr_proof_a/frames/{frame_ref}"
        ))
        .bearer_auth("proof-token")
        .send()
        .await
        .expect("frame");
    assert_eq!(frame_resp.status(), StatusCode::OK);
    assert_eq!(
        frame_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("image/jpeg")
    );
    assert_eq!(
        frame_resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let bytes = frame_resp.bytes().await.expect("frame bytes");
    assert_eq!(bytes.as_ref(), &[0xFF, 0xD8, 0xAA, 0xBB, 0xFF, 0xD9]);

    // Cross-thread frame fetch -> 404 (per-thread chapter membership check!).
    let cross_resp = http
        .get(format!(
            "http://{addr}/api/control/proofs/thr_other/frames/{frame_ref}"
        ))
        .bearer_auth("proof-token")
        .send()
        .await
        .expect("cross");
    assert_eq!(cross_resp.status(), StatusCode::NOT_FOUND);

    // Malformed frame ref -> 400.
    let bad_ref = http
        .get(format!(
            "http://{addr}/api/control/proofs/thr_proof_a/frames/not-a-hex64"
        ))
        .bearer_auth("proof-token")
        .send()
        .await
        .expect("bad ref");
    assert_eq!(bad_ref.status(), StatusCode::BAD_REQUEST);

    server_handle.abort();
}
