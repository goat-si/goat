//! C-Gate R1 regression tests for phone device preview live-access revocation, held-input
//! release flushing, swipe preemption, concurrency caps, helper priming, and fail-closed gates.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{LiveAccessMode, RemoteLiveAccess};
use goat2_host_kit::live_access::LiveAccessFence;
use serde_json::{Value, json};
use tokio::sync::{Notify, oneshot};
use tokio_tungstenite::tungstenite::Message as TungMsg;

use super::ws_proxy::MAX_DEVICE_PREVIEW_WS_SESSIONS;
use super::ws_tests::{
    UpstreamWsMsg, assert_security_headers, next_text_json, spawn_ws_harness, ws_request,
};

#[tokio::test]
async fn b19_r1_transient_control_off_view_and_control_off_control_revoke_device_stream() {
    for restored_mode in [LiveAccessMode::View, LiveAccessMode::Control] {
        let fence = LiveAccessFence::new(RemoteLiveAccess {
            devices: LiveAccessMode::Control,
            desktop: LiveAccessMode::Off,
            browser: LiveAccessMode::Off,
        });
        let h = spawn_ws_harness(Some(fence.clone()), None).await;
        let req = ws_request(
            h.phone_addr,
            "/ws/device-stream?device=SIM-UUID-1&hostId=local&platform=ios",
            "owner",
        );
        let (mut ws, resp) = tokio_tungstenite::connect_async(req)
            .await
            .expect("connect ios");
        // P3 #1: 101 Switching Protocols carries security headers.
        assert_security_headers(resp.headers());

        // Drain initial screen + input=true frames.
        let _ = next_text_json(&mut ws).await;
        let _ = next_text_json(&mut ws).await;

        // Instantaneous Control -> Off -> View/Control must latch saw_off synchronously and close!
        fence.set(RemoteLiveAccess {
            devices: LiveAccessMode::Off,
            desktop: LiveAccessMode::Off,
            browser: LiveAccessMode::Off,
        });
        fence.set(RemoteLiveAccess {
            devices: restored_mode,
            desktop: LiveAccessMode::Off,
            browser: LiveAccessMode::Off,
        });

        let unauth = next_text_json(&mut ws).await;
        assert_eq!(
            unauth["type"], "unauthorized",
            "restored_mode={restored_mode:?} must still close on transient Off"
        );
    }
}

#[tokio::test]
async fn b19_r1_held_touch_and_keys_flush_releases_on_control_lowering_and_disconnect() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let mut h = spawn_ws_harness(Some(fence.clone()), None).await;

    // 1. iOS Simulator: touch begin + key down, then lower Control -> View => owed end + key up!
    let req = ws_request(
        h.phone_addr,
        "/ws/device-stream?device=SIM-UUID-1&hostId=local&platform=ios",
        "owner",
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect ios");
    let _ = next_text_json(&mut ws).await;
    let _ = next_text_json(&mut ws).await;

    // P2 #2: verify serve-sim helper stream.mjpeg priming fired before WS connect.
    assert!(
        h.recorded_http.lock().expect("http").iter().any(
            |(m, pq, _)| m == "GET" && pq.contains("/serve-sim/helper/SIM-UUID-1/stream.mjpeg")
        ),
        "iOS /ws/device-stream must prime serve-sim helper stream.mjpeg"
    );

    // P3 #3: out-of-range iOS HID usage (0xFF00) must be ignored.
    ws.send(TungMsg::Text(
        r#"{"type":"key","phase":"down","usage":65280}"#.into(),
    ))
    .await
    .expect("bad usage");
    ws.send(TungMsg::Text(
        r#"{"type":"touch","phase":"begin","x":0.3,"y":0.7}"#.into(),
    ))
    .await
    .expect("touch begin");
    ws.send(TungMsg::Text(
        r#"{"type":"key","phase":"down","usage":40}"#.into(),
    ))
    .await
    .expect("key down");

    // Read the 2 valid frames (0x03 begin, 0x06 down; out-of-range key skipped).
    let m1 = tokio::time::timeout(Duration::from_secs(3), h.upstream_ws_rx.recv())
        .await
        .expect("m1")
        .expect("msg");
    let m2 = tokio::time::timeout(Duration::from_secs(3), h.upstream_ws_rx.recv())
        .await
        .expect("m2")
        .expect("msg");
    let (UpstreamWsMsg::Binary(b1), UpstreamWsMsg::Binary(b2)) = (m1, m2) else {
        panic!("expected binary frames");
    };
    assert_eq!(b1[0], 0x03);
    assert_eq!(b2[0], 0x06);

    // Lower Control -> View while pointer & key are held: host must flush touch end + key up!
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::View,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let lowered = next_text_json(&mut ws).await;
    assert_eq!(lowered["type"], "input");
    assert_eq!(lowered["connected"], false);

    let r1 = tokio::time::timeout(Duration::from_secs(3), h.upstream_ws_rx.recv())
        .await
        .expect("r1")
        .expect("msg");
    let r2 = tokio::time::timeout(Duration::from_secs(3), h.upstream_ws_rx.recv())
        .await
        .expect("r2")
        .expect("msg");
    let (UpstreamWsMsg::Binary(rb1), UpstreamWsMsg::Binary(rb2)) = (r1, r2) else {
        panic!("expected binary release frames");
    };
    assert_eq!(rb1[0], 0x03);
    let rb1_json: Value = serde_json::from_slice(&rb1[1..]).expect("json");
    assert_eq!(rb1_json["type"], "end");
    assert_eq!(rb2[0], 0x06);
    let rb2_json: Value = serde_json::from_slice(&rb2[1..]).expect("json");
    assert_eq!(rb2_json["type"], "up");
    assert_eq!(rb2_json["usage"], 40);
    let _ = ws.close(None).await;

    // 2. Client disconnect mid-drag on Android flushes touch up!
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let req2 = ws_request(
        h.phone_addr,
        "/ws/device-stream?device=emulator-5554&hostId=local&platform=android",
        "owner",
    );
    let (mut ws2, _) = tokio_tungstenite::connect_async(req2)
        .await
        .expect("connect android");
    let _ = next_text_json(&mut ws2).await;
    ws2.send(TungMsg::Text(
        r#"{"type":"touch","phase":"begin","x":0.5,"y":0.5}"#.into(),
    ))
    .await
    .expect("touch begin");
    let _down = tokio::time::timeout(Duration::from_secs(3), h.upstream_ws_rx.recv())
        .await
        .expect("down")
        .expect("msg");
    drop(ws2);
    let up = tokio::time::timeout(Duration::from_secs(3), h.upstream_ws_rx.recv())
        .await
        .expect("disconnect flush up")
        .expect("msg");
    let UpstreamWsMsg::Text(up_text) = up else {
        panic!("expected android touch up text frame");
    };
    let up_json: Value = serde_json::from_str(&up_text).expect("json");
    assert_eq!(up_json["type"], "touch");
    assert_eq!(up_json["action"], "up");
}

#[tokio::test]
async fn b19_r1_mid_swipe_revocation_preempts_sleep_and_flushes_release() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let mut h = spawn_ws_harness(Some(fence.clone()), None).await;
    let req = ws_request(
        h.phone_addr,
        "/ws/device-stream?device=SIM-UUID-1&hostId=local&platform=ios",
        "owner",
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect ios");
    let _ = next_text_json(&mut ws).await;
    let _ = next_text_json(&mut ws).await;

    // Start a long 4-second swipe, then revoke after the first touch-begin lands upstream.
    ws.send(TungMsg::Text(
        r#"{"type":"swipe","x1":0.1,"y1":0.8,"x2":0.1,"y2":0.2,"durationMs":4000}"#.into(),
    ))
    .await
    .expect("send swipe");

    let first = tokio::time::timeout(Duration::from_secs(2), h.upstream_ws_rx.recv())
        .await
        .expect("begin")
        .expect("msg");
    let UpstreamWsMsg::Binary(b) = first else {
        panic!("expected begin binary");
    };
    assert_eq!(b[0], 0x03);

    let revoked_at = Instant::now();
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::View,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });

    // Must preempt immediately (well under 1s, NOT waiting 4s) and flush the owed `end` release!
    let mut saw_end = false;
    while revoked_at.elapsed() < Duration::from_secs(1) {
        if let Ok(Some(UpstreamWsMsg::Binary(bytes))) =
            tokio::time::timeout(Duration::from_millis(500), h.upstream_ws_rx.recv()).await
            && bytes[0] == 0x03
            && let Ok(v) = serde_json::from_slice::<Value>(&bytes[1..])
            && v["type"] == "end"
        {
            saw_end = true;
            break;
        }
    }
    assert!(saw_end, "mid-swipe revocation must flush owed touch end");
    assert!(
        revoked_at.elapsed() < Duration::from_secs(1),
        "swipe sleep must be preempted immediately on live access revocation"
    );
    let lowered = next_text_json(&mut ws).await;
    assert_eq!(lowered["type"], "input");
    assert_eq!(lowered["connected"], false);
}

#[tokio::test]
async fn b19_r1_concurrency_cap_non_owner_phone_gate_and_fail_closed_input() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let h = spawn_ws_harness(Some(fence.clone()), None).await;
    let client = reqwest::Client::new();
    let base = format!("http://{}", h.phone_addr);

    // Non-owner / unlisted browser / temp-web refused 403 on both WS routes.
    for who in ["reader", "verified-browser", "temp-web"] {
        for path in [
            "/ws/device-stream?device=SIM-1&platform=ios",
            "/api/device-hub/vendor/serve-emu/ws?device=emulator-5554&video=0",
        ] {
            let resp = client
                .get(format!("{base}{path}"))
                .header("x-test-phone", who)
                .send()
                .await
                .expect("non-owner ws");
            assert_eq!(
                resp.status(),
                StatusCode::FORBIDDEN,
                "who={who} path={path}"
            );
            assert_security_headers(resp.headers());
        }
    }

    // Open MAX_DEVICE_PREVIEW_WS_SESSIONS (8) concurrent WS connections; 9th must return 429!
    let mut sockets = Vec::new();
    for i in 0..MAX_DEVICE_PREVIEW_WS_SESSIONS {
        let req = ws_request(
            h.phone_addr,
            &format!("/api/device-hub/vendor/serve-emu/ws?device=emulator-{i}&video=0"),
            "owner",
        );
        let (ws, resp) = tokio_tungstenite::connect_async(req)
            .await
            .expect("open within cap");
        assert_security_headers(resp.headers());
        sockets.push(ws);
    }
    let ninth_req = ws_request(
        h.phone_addr,
        "/api/device-hub/vendor/serve-emu/ws?device=emulator-9&video=0",
        "owner",
    );
    let ninth_err = tokio_tungstenite::connect_async(ninth_req)
        .await
        .expect_err("9th WS must be rejected 429");
    match ninth_err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_security_headers(resp.headers());
        }
        other => panic!("expected HTTP 429, got {other:?}"),
    }

    // Closing one socket releases its permit deterministically once the close handshake & upstream
    // teardown finish, so a new connection succeeds without any fixed sleep.
    let closed_wait = h.upstream_ws_closed.notified();
    if let Some(mut one) = sockets.pop() {
        let _ = one.close(None).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            while one.next().await.is_some() {}
        })
        .await;
        drop(one);
    }
    tokio::time::timeout(Duration::from_secs(2), closed_wait)
        .await
        .expect("upstream serve-emu ws must observe close");
    let reopened = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let req = ws_request(
                h.phone_addr,
                "/api/device-hub/vendor/serve-emu/ws?device=emulator-reopen&video=0",
                "owner",
            );
            if let Ok((ws, _)) = tokio_tungstenite::connect_async(req).await {
                break ws;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("closing a WS must release its concurrency permit");
    sockets.push(reopened);

    // PhoneGate::close_all() immediately cuts active WS streams with unauthorized.
    h.gate.close_all();
    let mut first = sockets.remove(0);
    let mut saw_unauth = false;
    for _ in 0..4 {
        match tokio::time::timeout(Duration::from_secs(2), first.next()).await {
            Ok(Some(Ok(TungMsg::Text(t)))) if t.contains("\"unauthorized\"") => {
                saw_unauth = true;
                break;
            }
            Ok(Some(Ok(TungMsg::Text(_)))) => continue,
            _ => break,
        }
    }
    assert!(saw_unauth, "PhoneGate::close_all must emit unauthorized");
    drop(sockets);

    // Fail-closed POST /api/device/input when live_access() is None or Off.
    let h_none = spawn_ws_harness(None, None).await;
    let resp_none = client
        .post(format!("http://{}/api/device/input", h_none.phone_addr))
        .header("x-test-phone", "owner")
        .json(&json!({"deviceId": "SIM-1", "input": {"type": "releaseHid"}}))
        .send()
        .await
        .expect("none fence");
    assert_eq!(resp_none.status(), StatusCode::FORBIDDEN);
    assert_security_headers(resp_none.headers());
    let body_none: Value = resp_none.json().await.expect("json");
    assert_eq!(body_none["code"], "live_access_off");

    let fence_off = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Off,
        desktop: LiveAccessMode::Control,
        browser: LiveAccessMode::Control,
    });
    let h_off = spawn_ws_harness(Some(fence_off), None).await;
    let resp_off = client
        .post(format!("http://{}/api/device/input", h_off.phone_addr))
        .header("x-test-phone", "owner")
        .json(&json!({"deviceId": "SIM-1", "input": {"type": "tap", "x": 100, "y": 100}}))
        .send()
        .await
        .expect("off fence");
    assert_eq!(resp_off.status(), StatusCode::FORBIDDEN);
    assert_security_headers(resp_off.headers());
    let body_off: Value = resp_off.json().await.expect("json");
    assert_eq!(body_off["code"], "live_access_off");
    assert!(h_off.recorded_inputs.lock().expect("inputs").is_empty());
}

#[tokio::test]
async fn b19_post_device_input_drops_inflight_command_when_live_access_revoked() {
    let fence = LiveAccessFence::new(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let entered = Arc::new(Notify::new());
    let (release_tx, release_rx) = oneshot::channel();
    let release_slot = Arc::new(Mutex::new(Some(release_rx)));
    let h = spawn_ws_harness(Some(fence.clone()), Some((entered.clone(), release_slot))).await;
    let client = reqwest::Client::new();
    let url = format!("http://{}/api/device/input", h.phone_addr);

    let req_task = tokio::spawn(async move {
        client
            .post(url)
            .header("x-test-phone", "owner")
            .json(&json!({
                "deviceId": "SIM-UUID-1",
                "hostId": "local",
                "input": { "type": "tap", "x": 2000, "y": 3000 }
            }))
            .send()
            .await
            .expect("inflight input")
    });
    entered.notified().await;
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::View,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    fence.set(RemoteLiveAccess {
        devices: LiveAccessMode::Control,
        desktop: LiveAccessMode::Off,
        browser: LiveAccessMode::Off,
    });
    let _ = release_tx.send(());
    let resp = req_task.await.expect("join");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_security_headers(resp.headers());
    let body: Value = resp.json().await.expect("json");
    assert_eq!(body["code"], "live_access_revoked");
    assert!(
        h.recorded_inputs.lock().expect("inputs").is_empty(),
        "revoked in-flight input must not execute"
    );
}
