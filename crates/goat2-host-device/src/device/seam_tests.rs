//! Seam tests: `DeviceService`, the hub proxy, media tickets and agent session release over `FakeDeviceHost`, so
//! they run on Linux CI without Node.js or a simulator.

use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::http::StatusCode;
use futures_util::{Stream, StreamExt};

use super::mjpeg::WebRtcPeerRegistry;
use super::proxy::{MediaTicketStore, router_with_state};
use super::proxy_tests::{offer_url, post_offer};
use super::proxy_tests::{proxy_state, spawn_router};
use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
use super::{
    DeviceCloseInput, DeviceConfigureInput, DeviceOpenInput, DevicePlatform, DeviceService,
    LOCAL_DEVICE_HOST_ID,
};

const SIM: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
const DEADLINE: Duration = Duration::from_secs(10);

fn open_input(thread_id: &str) -> DeviceOpenInput {
    DeviceOpenInput {
        thread_id: thread_id.to_owned(),
        host_id: None,
        device_id: SIM.to_owned(),
        platform: DevicePlatform::Ios,
        boot: Some(true),
    }
}

fn mjpeg_url(base: &str, ticket: &str) -> String {
    format!("{base}/api/device-hub/vendor/serve-sim/helper/{SIM}/stream.mjpeg?wsTicket={ticket}")
}

/// Highest hub sequence number (`fake-jpeg-<seq>`) in `buf`; a number cut at the buffer end reads low, never high.
fn max_frame(buf: &str) -> Option<usize> {
    buf.match_indices("fake-jpeg-")
        .filter_map(|(i, m)| {
            let digits: String = buf[i + m.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
        .max()
}

/// Read the proxied MJPEG body until a part with hub sequence `>= min_seq` arrives (bounded by `DEADLINE`).
async fn wait_for_frame(
    body: &mut (impl Stream<Item = reqwest::Result<Bytes>> + Unpin),
    buf: &mut String,
    min_seq: usize,
) -> Result<usize, &'static str> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        if let Some(seq) = max_frame(buf).filter(|&seq| seq >= min_seq) {
            return Ok(seq);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, body.next()).await {
            Err(_) => return Err("no new MJPEG part before the deadline"),
            Ok(None) => return Err("MJPEG stream ended"),
            Ok(Some(Err(_))) => return Err("MJPEG stream failed"),
            Ok(Some(Ok(chunk))) => buf.push_str(&String::from_utf8_lossy(&chunk)),
        }
    }
}

/// True once the proxied body ends (bounded by `DEADLINE`).
async fn wait_for_end(body: &mut (impl Stream<Item = reqwest::Result<Bytes>> + Unpin)) -> bool {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, body.next()).await {
            Err(_) => return false,
            Ok(None | Some(Err(_))) => return true,
            Ok(Some(Ok(_))) => {}
        }
    }
}

async fn wait_until(mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + DEADLINE;
    while !cond() {
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    true
}

/// P2-2: an expired media ticket refuses new requests but leaves streams it opened running (GOAT 1
/// `SessionSocketLifetime.ts` ends media only on session invalidation or access denial); `revoke` and
/// `revoke_all` still end them.
#[tokio::test]
async fn ticket_expiry_refuses_new_requests_but_keeps_live_streams_until_revoked() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, false).await;
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;
    let client = reqwest::Client::new();
    let base = format!("http://{addr}");

    let ticket_a = tickets.mint(None).unwrap().ticket;
    let ticket_b = tickets.mint(None).unwrap().ticket;
    let resp_a = client
        .get(mjpeg_url(&base, &ticket_a))
        .send()
        .await
        .unwrap();
    let resp_b = client
        .get(mjpeg_url(&base, &ticket_b))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_a.status(), StatusCode::OK);
    assert_eq!(resp_b.status(), StatusCode::OK);
    let (mut body_a, mut buf_a) = (resp_a.bytes_stream(), String::new());
    let (mut body_b, mut buf_b) = (resp_b.bytes_stream(), String::new());
    // Both fake streams prove they run before the tickets expire.
    wait_for_frame(&mut body_a, &mut buf_a, 0).await.unwrap();
    wait_for_frame(&mut body_b, &mut buf_b, 0).await.unwrap();
    assert_eq!(fake.hub().active_streams(), 2);

    // Expired tickets admit no new request.
    for ticket in [&ticket_a, &ticket_b] {
        tickets.expire_now(ticket);
        let status = client
            .get(format!(
                "{base}/api/device-hub/api/devices?wsTicket={ticket}"
            ))
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    // Live streams keep delivering parts the hub produced after the expiry.
    let after_expiry = fake.hub().frames_sent();
    wait_for_frame(&mut body_a, &mut buf_a, after_expiry)
        .await
        .expect("stream A must outlive its ticket");
    wait_for_frame(&mut body_b, &mut buf_b, after_expiry)
        .await
        .expect("stream B must outlive its ticket");
    assert_eq!(fake.hub().active_streams(), 2);

    // Revoking the expired ticket A ends stream A (and its upstream) only.
    assert!(tickets.revoke(&ticket_a));
    assert!(wait_for_end(&mut body_a).await, "revoke must end stream A");
    assert!(wait_until(|| fake.hub().active_streams() == 1).await);
    let after_revoke = fake.hub().frames_sent();
    wait_for_frame(&mut body_b, &mut buf_b, after_revoke)
        .await
        .expect("stream B must survive revoking ticket A");

    // revoke_all ends the rest.
    tickets.revoke_all();
    assert!(
        wait_for_end(&mut body_b).await,
        "revoke_all must end stream B"
    );
    assert!(wait_until(|| fake.hub().active_streams() == 0).await);

    server.abort();
    svc.shutdown_all().await;
}

/// Review P1: the web client closes its WebRTC peer with the ticket it opened it with
/// (client-runtime device/stream.ts). After expiry that close must still reach the hub and free the peer's slot,
/// lock and ticket record, while the expired ticket admits nothing new.
#[tokio::test]
async fn an_expired_ticket_still_closes_its_own_webrtc_peer_but_admits_nothing_new() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, false).await;
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;
    let client = reqwest::Client::new();
    let base = format!("http://{addr}");
    let ticket = tickets.mint(None).unwrap().ticket;
    let owner = tickets.verify(&ticket, None, false).unwrap().owner;

    let opened = post_offer(&client, &base, &ticket, "peer-1").await;
    assert_eq!(opened.status(), StatusCode::OK);
    assert_eq!(peers.active_slots(&owner), 1);
    assert_eq!(
        tickets.stream_holds(&ticket),
        Some(1),
        "the peer watcher holds the ticket"
    );

    tickets.expire_now(&ticket);
    let refused = post_offer(&client, &base, &ticket, "peer-2").await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(fake.hub().log().webrtc_offers.len(), 1);

    let close_url = offer_url(&base, &ticket).replace("/webrtc/offer", "/webrtc/close");
    let closed = client
        .post(&close_url)
        .json(&serde_json::json!({ "sessionId": "peer-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(closed.status(), StatusCode::OK);
    assert_eq!(
        fake.hub().log().webrtc_closes,
        vec![(SIM.to_owned(), "peer-1".to_owned())]
    );
    assert_eq!(peers.active_slots(&owner), 0);
    assert_eq!(peers.lock_count(), 0);
    assert!(wait_until(|| tickets.stream_holds(&ticket) == Some(0)).await);

    // With nothing left running, the expired ticket closes nothing more and its record goes.
    let again = client
        .post(&close_url)
        .json(&serde_json::json!({ "sessionId": "peer-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(tickets.stream_holds(&ticket), None);

    server.abort();
    svc.shutdown_all().await;
}

/// Review P2: an SSE client that disconnects while no device state changes must release its ticket's stop
/// receiver, or the expired ticket would stay held forever.
#[tokio::test]
async fn an_sse_client_that_disconnects_releases_its_ticket_without_a_state_change() {
    let fake = FakeDeviceHost::new(Vec::new());
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake);
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;
    let ticket = tickets.mint(None).unwrap().ticket;

    let mut sse = reqwest::Client::new()
        .get(format!("http://{addr}/api/device/events?wsTicket={ticket}"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse.status(), StatusCode::OK);
    let first = tokio::time::timeout(DEADLINE, sse.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&first).contains("event: state"));
    assert_eq!(tickets.stream_holds(&ticket), Some(1));

    drop(sse);
    assert!(
        wait_until(|| tickets.stream_holds(&ticket) == Some(0)).await,
        "the SSE task kept its stop receiver after the client left"
    );
    server.abort();
}

#[tokio::test]
async fn open_boots_and_attaches_through_the_hub_and_close_shuts_the_simulator_down() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16")]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, false).await;
    assert!(
        svc.state()
            .await
            .devices
            .iter()
            .any(|d| d.id == SIM && !d.booted)
    );

    let session = svc.open(open_input("t-1")).await.unwrap();
    assert_eq!(session.device_id, SIM);
    assert_eq!(session.host_id, LOCAL_DEVICE_HOST_ID);
    let log = fake.hub().log();
    assert_eq!(log.boots, vec![SIM.to_owned()]);
    assert_eq!(log.attaches, vec![SIM.to_owned()]);
    let state = svc.state().await;
    assert!(state.devices.iter().any(|d| d.id == SIM && d.booted));
    assert_eq!(state.sessions.len(), 1);

    // A booted simulator is attached again, never booted twice.
    svc.open(open_input("t-2")).await.unwrap();
    let log = fake.hub().log();
    assert_eq!(log.boots.len(), 1);
    assert_eq!(log.attaches.len(), 2);
    assert_eq!(svc.sessions_for_thread("t-2").await.len(), 1);

    svc.close(DeviceCloseInput {
        host_id: None,
        thread_id: "t-1".to_owned(),
        device_id: None,
        shutdown: Some(true),
    })
    .await
    .unwrap();
    assert_eq!(fake.hub().log().shutdowns, vec![SIM.to_owned()]);
    let state = svc.state().await;
    assert!(state.devices.iter().any(|d| d.id == SIM && !d.booted));
    assert!(
        state.sessions.is_empty(),
        "a shut-down simulator keeps no sessions"
    );

    svc.shutdown_all().await;
    assert_eq!(svc.hub_origin().await, None);
    assert_eq!(fake.hub_starts(), 1);
}

#[tokio::test]
async fn open_is_refused_when_the_host_has_no_ios_platform() {
    let fake = FakeDeviceHost::without_ios();
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    let err = svc.open(open_input("t-1")).await.unwrap_err();
    assert_eq!(err.code, "device_platform_unavailable");
    assert_eq!(fake.hub_starts(), 0);
}

#[tokio::test]
async fn releasing_a_thread_drops_session_cleanly_without_external_cli() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, true).await;

    svc.open(open_input("t-1")).await.unwrap();
    let info = svc
        .agent_target("t-1", LOCAL_DEVICE_HOST_ID, SIM, DevicePlatform::Ios, None)
        .await
        .unwrap();
    assert!(info.command.is_empty());
    assert!(info.target_args.is_empty());
    assert!(info.quick_start.contains("screen.phone("));
    assert!(!info.quick_start.contains("agent-device"));

    svc.release_thread("t-1").await;
    assert!(svc.state().await.sessions.is_empty());
    assert_eq!(svc.agent_releaser.pending_count(), 0);

    // Repeating release is idempotent and leaves zero pending entries.
    svc.release_thread("t-1").await;
    assert_eq!(svc.agent_releaser.pending_count(), 0);

    // Calling agent_target after the session closed fails closed with device_not_open.
    let err = svc
        .agent_target("t-1", LOCAL_DEVICE_HOST_ID, SIM, DevicePlatform::Ios, None)
        .await
        .unwrap_err();
    assert_eq!(err.reason, "device_not_open");
    svc.shutdown_all().await;
}

/// Review round 2 P1: an expired ticket closes only a peer it still holds; a close naming another owner's peer,
/// or an unknown one, is refused and never reaches the hub.
#[tokio::test]
async fn an_expired_ticket_cannot_close_another_owners_webrtc_peer() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, false).await;
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;
    let client = reqwest::Client::new();
    let base = format!("http://{addr}");
    let ticket_a = tickets.mint(None).unwrap().ticket;
    let ticket_b = tickets.mint(None).unwrap().ticket;
    let owner_a = tickets.verify(&ticket_a, None, false).unwrap().owner;
    let owner_b = tickets.verify(&ticket_b, None, false).unwrap().owner;
    assert_eq!(
        post_offer(&client, &base, &ticket_a, "peer-a")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        post_offer(&client, &base, &ticket_b, "peer-b")
            .await
            .status(),
        StatusCode::OK
    );

    tickets.expire_now(&ticket_b);
    let close = |session: &'static str| {
        let client = client.clone();
        let url = offer_url(&base, &ticket_b).replace("/webrtc/offer", "/webrtc/close");
        async move {
            client
                .post(url)
                .json(&serde_json::json!({ "sessionId": session }))
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(close("peer-a").await, StatusCode::UNAUTHORIZED);
    assert_eq!(close("peer-unknown").await, StatusCode::UNAUTHORIZED);
    assert!(
        fake.hub().log().webrtc_closes.is_empty(),
        "a refused close must not reach the hub"
    );
    assert_eq!(peers.active_slots(&owner_a), 1);
    assert_eq!(peers.lock_count(), 2, "refused closes leave no lock behind");

    assert_eq!(close("peer-b").await, StatusCode::OK);
    assert_eq!(
        fake.hub().log().webrtc_closes,
        vec![(SIM.to_owned(), "peer-b".to_owned())]
    );
    assert_eq!(peers.active_slots(&owner_b), 0);
    assert_eq!(peers.active_slots(&owner_a), 1);

    server.abort();
    svc.shutdown_all().await;
}

/// Review round 2 P2: turning device support off through `DeviceService` itself (not the HTTP configure route)
/// revokes the media tickets, so a ticket SSE stream, generated locally and untouched by the hub shutting down, ends.
/// Turning support back on admits new tickets.
#[tokio::test]
async fn disabling_device_support_on_the_service_ends_ticket_sse_and_reenable_admits_new_tickets() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, false).await;
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let (addr, server) = spawn_router(router_with_state(proxy_state(&svc, &tickets, &peers))).await;
    let client = reqwest::Client::new();
    let events = |ticket: String| {
        let client = client.clone();
        async move {
            client
                .get(format!("http://{addr}/api/device/events?wsTicket={ticket}"))
                .send()
                .await
                .unwrap()
        }
    };

    let ticket = tickets.mint(None).unwrap().ticket;
    let resp = events(ticket.clone()).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut body = resp.bytes_stream();
    let first = tokio::time::timeout(DEADLINE, body.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&first).contains("event: state"));

    svc.configure(DeviceConfigureInput {
        enabled: Some(false),
        ..DeviceConfigureInput::default()
    })
    .await
    .unwrap();
    assert!(
        wait_for_end(&mut body).await,
        "disable must end the ticket SSE stream"
    );
    assert!(wait_until(|| tickets.stream_holds(&ticket).is_none()).await);
    assert_eq!(events(ticket).await.status(), StatusCode::UNAUTHORIZED);

    enable_device_support(&svc, false).await;
    let fresh = tickets.mint(None).unwrap().ticket;
    assert_eq!(events(fresh).await.status(), StatusCode::OK);

    server.abort();
    svc.shutdown_all().await;
}

/// Review round 2 P2: removing a ticket record cancels its expiry timer, so mint/revoke cycles leave no sleeping task
/// (the timer holds the ticket's stop sender: once it is gone, a receiver sees the channel closed).
#[tokio::test]
async fn revoking_a_ticket_cancels_its_expiry_timer() {
    let tickets = MediaTicketStore::default();
    let ticket = tickets.mint(None).unwrap().ticket;
    let auth = tickets.verify(&ticket, None, false).unwrap();
    assert!(tickets.revoke(&ticket));
    assert!(*auth.stop_rx.borrow());
    assert!(
        wait_until(|| auth.stop_rx.has_changed().is_err()).await,
        "the expiry timer still holds the revoked ticket"
    );
}

/// Light-check P2: a stop immediately followed by a re-enable (no yield between, so a boolean watch would coalesce to
/// "not stopped") must still revoke the tickets minted before it.
#[tokio::test]
async fn a_stop_coalesced_with_a_reenable_still_revokes_earlier_tickets() {
    let fake = FakeDeviceHost::new(Vec::new());
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake);
    let tickets = MediaTicketStore::default();
    let peers = WebRtcPeerRegistry::new();
    let _router = router_with_state(proxy_state(&svc, &tickets, &peers));
    let ticket = tickets.mint(None).unwrap().ticket;
    let auth = tickets.verify(&ticket, None, false).unwrap();

    svc.stop_media();
    let _ = svc.media_stop_tx.send(false);
    assert!(
        wait_until(|| *auth.stop_rx.borrow()).await,
        "the stop was lost behind the re-enable"
    );
    assert_eq!(tickets.stream_holds(&ticket), None);
}

/// #6793: closing the last session on a non-physical emulator/simulator calls
/// `PhoneEngineBridge::clear_ephemeral_pause` when NOT operator-paused, and skips it when
/// operator-paused or for a physical device.
#[tokio::test]
async fn issue_6793_close_clears_ephemeral_pause_for_unpaused_emulator_only() {
    use super::{DeviceSession, DeviceSummary, PhoneEngineBridge, StdMutex};
    use std::sync::Arc;

    struct RecordingBridge {
        cleared: StdMutex<Vec<String>>,
    }
    #[async_trait::async_trait]
    impl PhoneEngineBridge for RecordingBridge {
        fn is_emergency_stopped(&self) -> bool {
            false
        }
        fn is_device_stopped(&self, _device_id: &str) -> bool {
            false
        }
        async fn resume_device(&self, _device_id: &str) {}
        async fn resume_all(&self) {}
        async fn clear_ephemeral_pause(&self, device_id: &str) {
            self.cleared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(device_id.to_owned());
        }
    }

    let emu_unpaused = DeviceSummary {
        host_id: LOCAL_DEVICE_HOST_ID.to_owned(),
        id: "emulator-5554".to_owned(),
        platform: DevicePlatform::Android,
        name: "Pixel_8".to_owned(),
        version: "15".to_owned(),
        booted: true,
        physical: false,
        transport: None,
        paused: None,
        allow_control: None,
        locked: None,
        wait_auth: None,
    };
    let emu_paused = DeviceSummary {
        id: "emulator-5556".to_owned(),
        ..emu_unpaused.clone()
    };
    let physical_android = DeviceSummary {
        id: "R5CR123456".to_owned(),
        physical: true,
        ..emu_unpaused.clone()
    };
    let disconnected_physical_android = DeviceSummary {
        id: "R5CR999999".to_owned(),
        physical: true,
        ..emu_unpaused.clone()
    };

    let fake = FakeDeviceHost::new(Vec::new());
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake);
    let bridge = Arc::new(RecordingBridge {
        cleared: StdMutex::new(Vec::new()),
    });
    svc.attach_phone_bridge(bridge.clone());
    enable_device_support(&svc, false).await;

    // Seed devices (deliberately omitting disconnected_physical_android from `devices` to verify
    // fail-closed physical exclusion when a USB phone unplugs before session close).
    svc.publish(false, |cur, _| {
        let mut next = cur.clone();
        next.devices = vec![
            emu_unpaused.clone(),
            emu_paused.clone(),
            physical_android.clone(),
        ];
        next
    });
    for dev in [
        &emu_unpaused,
        &emu_paused,
        &physical_android,
        &disconnected_physical_android,
    ] {
        svc.register_session(
            LOCAL_DEVICE_HOST_ID,
            DeviceSession {
                thread_id: "thr-6793".to_owned(),
                host_id: LOCAL_DEVICE_HOST_ID.to_owned(),
                device_id: dev.id.clone(),
                platform: dev.platform,
                opened_at: "2026-12-20T00:00:00Z".to_owned(),
            },
        )
        .await
        .unwrap();
    }
    // Operator explicitly pauses emulator-5556.
    svc.pause_device(Some(LOCAL_DEVICE_HOST_ID), "emulator-5556")
        .await
        .unwrap();

    // Closing all three sessions must clear ephemeral pause ONLY for unpaused emulator-5554.
    svc.close(DeviceCloseInput {
        host_id: Some(LOCAL_DEVICE_HOST_ID.to_owned()),
        thread_id: "thr-6793".to_owned(),
        device_id: None,
        shutdown: Some(false),
    })
    .await
    .unwrap();

    let cleared = bridge.cleared.lock().unwrap().clone();
    assert_eq!(
        cleared,
        vec!["emulator-5554".to_owned()],
        "only unpaused non-physical emulator should trigger clear_ephemeral_pause"
    );

    svc.shutdown_all().await;
}
