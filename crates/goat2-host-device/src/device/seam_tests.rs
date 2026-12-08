//! Seam tests: `DeviceService`, the hub proxy, media tickets and agent session release over `FakeDeviceHost`, so
//! they run on Linux CI without Node.js or a simulator.

use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::http::StatusCode;
use futures_util::{Stream, StreamExt};

use super::agent::agent_device_session;
use super::host::DeviceHost as _;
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
async fn releasing_a_thread_closes_its_agent_session_on_the_daemon() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, true).await;
    let session_name = agent_device_session("t-1", LOCAL_DEVICE_HOST_ID, SIM);

    svc.open(open_input("t-1")).await.unwrap();
    let info = svc
        .agent_target("t-1", LOCAL_DEVICE_HOST_ID, SIM, DevicePlatform::Ios, None)
        .await
        .unwrap();
    assert!(info.target_args.contains(&session_name));
    assert_eq!(fake.agent_starts(), 1);

    svc.release_thread("t-1").await;
    assert_eq!(fake.agent().closed_sessions(), vec![session_name.clone()]);
    assert!(svc.state().await.sessions.is_empty());
    assert_eq!(svc.agent_releaser.pending_count(), 0);

    // Nothing is left to close a second time.
    svc.release_thread("t-1").await;
    assert_eq!(fake.agent().closed_sessions().len(), 1);
    svc.shutdown_all().await;
}

#[tokio::test]
async fn a_session_whose_daemon_is_gone_stays_queued_until_a_later_release_closes_it() {
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
    enable_device_support(&svc, true).await;
    let session_name = agent_device_session("t-1", LOCAL_DEVICE_HOST_ID, SIM);

    svc.open(open_input("t-1")).await.unwrap();
    svc.agent_target("t-1", LOCAL_DEVICE_HOST_ID, SIM, DevicePlatform::Ios, None)
        .await
        .unwrap();

    // The daemon dies: the release falls back to the issued config, whose proxy has no live upstream.
    fake.stop_agent().await;
    svc.release_thread("t-1").await;
    assert!(svc.state().await.sessions.is_empty());
    assert_eq!(svc.agent_releaser.pending_count(), 1);
    assert!(fake.agent().closed_sessions().is_empty());

    // The daemon comes back (a later agent target); the next release closes the queued session.
    svc.open(open_input("t-2")).await.unwrap();
    svc.agent_target("t-2", LOCAL_DEVICE_HOST_ID, SIM, DevicePlatform::Ios, None)
        .await
        .unwrap();
    assert_eq!(fake.agent_starts(), 2);
    svc.release_thread("t-1").await;
    assert_eq!(fake.agent().closed_sessions(), vec![session_name]);
    assert_eq!(svc.agent_releaser.pending_count(), 0);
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

/// Two projects on one host: thread `t-a` of `proj-a` holds `SIM` open, thread `t-b` of `proj-b` holds `SIM_B`, and
/// each was given agent access through `device.open`'s `agent_target`.
struct TwoProjects {
    fake: std::sync::Arc<FakeDeviceHost>,
    svc: std::sync::Arc<DeviceService>,
    _tmp: tempfile::TempDir,
    http: reqwest::Client,
    proxy_url: String,
    tok_a: String,
    tok_b: String,
    session_a: String,
    session_b: String,
}

const SIM_B: &str = "5B1C9D2E-3F40-4A5B-8C6D-7E8F90A1B2C3";

impl TwoProjects {
    async fn start() -> Self {
        use std::collections::BTreeMap;

        use super::agent::agent_device_config_path_for;

        let fake = FakeDeviceHost::new(vec![
            FakeHubDevice::ios(SIM, "iPhone A").booted(),
            FakeHubDevice::ios(SIM_B, "iPhone B").booted(),
        ]);
        let tmp = tempfile::tempdir().unwrap();
        let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui".to_owned(), fake.clone());
        let overrides = BTreeMap::from([
            ("proj-a".to_owned(), Some(true)),
            ("proj-b".to_owned(), Some(true)),
        ]);
        svc.configure(DeviceConfigureInput {
            enabled: Some(true),
            agent_access_enabled: Some(false),
            onboarding_completed: Some(true),
            block_sensitive_apps: None,
            project_agent_access: Some(overrides),
        })
        .await
        .unwrap();
        let mut tokens = Vec::new();
        for (thread, device, project) in [("t-a", SIM, "proj-a"), ("t-b", SIM_B, "proj-b")] {
            svc.open(DeviceOpenInput {
                device_id: device.to_owned(),
                ..open_input(thread)
            })
            .await
            .unwrap();
            svc.agent_target(
                thread,
                LOCAL_DEVICE_HOST_ID,
                device,
                DevicePlatform::Ios,
                Some(project),
            )
            .await
            .unwrap();
            let path =
                agent_device_config_path_for(tmp.path(), LOCAL_DEVICE_HOST_ID, Some(project));
            let cfg: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            tokens.push((
                cfg["daemonBaseUrl"].as_str().unwrap().to_owned(),
                cfg["daemonAuthToken"].as_str().unwrap().to_owned(),
            ));
        }
        let [(proxy_url, tok_a), (_, tok_b)] = <[(String, String); 2]>::try_from(tokens).unwrap();
        Self {
            fake,
            svc,
            _tmp: tmp,
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            proxy_url,
            tok_a,
            tok_b,
            session_a: agent_device_session("t-a", LOCAL_DEVICE_HOST_ID, SIM),
            session_b: agent_device_session("t-b", LOCAL_DEVICE_HOST_ID, SIM_B),
        }
    }

    async fn rpc(&self, token: &str, mut params: serde_json::Value) -> reqwest::Response {
        self.rpc_with_id(token, serde_json::json!(7), params.take())
            .await
    }

    async fn rpc_with_id(
        &self,
        token: &str,
        id: serde_json::Value,
        mut params: serde_json::Value,
    ) -> reqwest::Response {
        params["token"] = serde_json::json!(token);
        self.http
            .post(format!("{}/rpc", self.proxy_url))
            .bearer_auth(token)
            .json(&serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": "agent_device.command", "params": params }))
            .send()
            .await
            .unwrap()
    }

    async fn get(&self, token: &str, path: &str) -> reqwest::Response {
        self.http
            .get(format!("{}{path}", self.proxy_url))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    async fn close(&self, thread: &str) {
        self.svc
            .close(DeviceCloseInput {
                host_id: None,
                thread_id: thread.to_owned(),
                device_id: None,
                shutdown: Some(false),
            })
            .await
            .unwrap();
    }
}

#[track_caller]
fn refused(status: StatusCode, what: &str) {
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "{what} must be refused at the proxy"
    );
}

/// N18 R3-P1-1: the host daemon proxy enforces project ownership for every session operation. A token issued to
/// project A reaches only sessions `device.open` named for project A's threads, each pinned to that thread's device;
/// it can neither name project B's session nor point its own session at project B's simulator.
#[tokio::test]
async fn a_project_a_session_cannot_drive_project_b_simulator() {
    use serde_json::json;

    let t = TwoProjects::start().await;
    let (a, b) = (&t.session_a, &t.session_b);

    // Project A names project B's session (with or without B's device): refused before the daemon.
    let status = t
        .rpc(&t.tok_a, json!({ "session": b, "command": "snapshot" }))
        .await
        .status();
    refused(status, "project B's session under project A's token");
    let status = t
        .rpc(&t.tok_a, json!({ "session": b, "command": "press", "flags": { "platform": "ios", "udid": SIM_B } }))
        .await
        .status();
    refused(
        status,
        "project B's session and simulator under project A's token",
    );
    // Project A's own session pointed at project B's simulator, or at a device picked by name.
    let status = t
        .rpc(
            &t.tok_a,
            json!({ "session": a, "command": "open", "flags": { "udid": SIM_B } }),
        )
        .await
        .status();
    refused(
        status,
        "project A's session pointed at project B's simulator",
    );
    let status = t
        .rpc(
            &t.tok_a,
            json!({ "session": a, "command": "open", "flags": { "device": "iPhone B" } }),
        )
        .await
        .status();
    refused(status, "project A's session selecting a device by name");
    // No session names the daemon's shared "default" session, which no project owns.
    let status = t
        .rpc(&t.tok_a, json!({ "command": "snapshot" }))
        .await
        .status();
    refused(status, "a request without a session");
    // A tenant would move the session into another namespace the proxy does not check.
    let status = t
        .rpc(
            &t.tok_a,
            json!({ "session": a, "command": "snapshot", "meta": { "tenantId": "other" } }),
        )
        .await
        .status();
    refused(status, "a tenant-scoped session");
    let status = t
        .get(&t.tok_a, &format!("/sessions/{b}/requests/r-1/diagnostics"))
        .await
        .status();
    refused(status, "project B's diagnostics under project A's token");
    assert!(
        t.fake.agent().commands().is_empty(),
        "a refused request reached the daemon: {:?}",
        t.fake.agent().commands()
    );

    // Each project drives its own session, pinned to its own simulator. Project A sends what the pinned
    // agent-device 0.21.36 CLI sends for `snapshot -i <device.open flags>` (captured from the real CLI).
    let ok = t
        .rpc(
            &t.tok_a,
            json!({
                "session": a,
                "command": "snapshot",
                "positionals": [],
                "flags": {
                    "daemonBaseUrl": t.proxy_url,
                    "platform": "ios",
                    "udid": SIM,
                    "snapshotInteractiveOnly": true,
                    "verbose": false,
                    "session": a
                },
                "meta": {
                    "requestId": "ab9abb58e470457f",
                    "cwd": "/tmp",
                    "sessionExplicit": true,
                    "debug": false,
                    "lockPolicy": "reject",
                    "lockPlatform": "ios"
                }
            }),
        )
        .await;
    assert_eq!(ok.status(), StatusCode::OK);
    let ok = t
        .rpc(&t.tok_b, json!({ "session": b, "command": "press", "flags": { "platform": "ios", "udid": SIM_B } }))
        .await;
    assert_eq!(ok.status(), StatusCode::OK);
    let seen = t.fake.agent().commands();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0]["session"], json!(a));
    assert_eq!(seen[0]["flags"]["udid"], json!(SIM));
    assert_eq!(seen[0]["flags"]["platform"], json!("ios"));
    assert_eq!(seen[1]["session"], json!(b));
    assert_eq!(seen[1]["flags"]["udid"], json!(SIM_B));

    // Closing project A's device ends its session grant; project B keeps its own.
    t.close("t-a").await;
    let status = t
        .rpc(&t.tok_a, json!({ "session": a, "command": "snapshot" }))
        .await
        .status();
    refused(status, "a session whose device the thread closed");
    let ok = t
        .rpc(&t.tok_b, json!({ "session": b, "command": "snapshot" }))
        .await;
    assert_eq!(ok.status(), StatusCode::OK);
    t.svc.shutdown_all().await;
}

/// N18 R4-P1-1: a batch step's own flags or input win over the request's, so each step is checked and pinned too;
/// replay and test scripts, which the proxy cannot read, are refused.
#[tokio::test]
async fn a_batch_step_cannot_drive_project_b_simulator() {
    use serde_json::json;

    let t = TwoProjects::start().await;
    let a = &t.session_a;

    for step in [
        json!({ "command": "press", "positionals": ["@e1"], "flags": { "udid": SIM_B } }),
        json!({ "command": "open", "input": { "udid": SIM_B } }),
        json!({ "command": "boot", "flags": { "device": "iPhone B" } }),
    ] {
        let status = t
            .rpc(
                &t.tok_a,
                json!({ "session": a, "command": "batch", "flags": { "batchSteps": [step] } }),
            )
            .await
            .status();
        refused(
            status,
            &format!("a batch step selecting project B's simulator: {step}"),
        );
    }
    let status = t
        .rpc(
            &t.tok_a,
            json!({ "session": a, "command": "replay", "positionals": ["/tmp/flow.ad"] }),
        )
        .await
        .status();
    refused(status, "a replay script the proxy cannot read");
    assert!(t.fake.agent().commands().is_empty());
    let ok = t
        .rpc(
            &t.tok_a,
            json!({ "session": a, "command": "batch", "flags": { "batchSteps": [{ "command": "snapshot" }] } }),
        )
        .await;
    assert_eq!(ok.status(), StatusCode::OK);
    let seen = t.fake.agent().commands();
    assert_eq!(
        seen[0]["flags"]["batchSteps"][0]["flags"]["udid"],
        json!(SIM)
    );
    assert_eq!(seen[0]["meta"]["lockPolicy"], json!("reject"));
    t.svc.shutdown_all().await;
}

/// N18 R4-P1-2: project B's screenshot artifact downloads only for project B; the inventory lists every project's.
#[tokio::test]
async fn project_a_cannot_download_project_b_artifacts() {
    use serde_json::json;

    let t = TwoProjects::start().await;
    let b = &t.session_b;
    let shot = t
        .rpc(&t.tok_b, json!({ "session": b, "command": "screenshot" }))
        .await;
    assert_eq!(shot.status(), StatusCode::OK);
    let b_artifact = format!("/artifacts/art-{b}");
    refused(
        t.get(&t.tok_a, &b_artifact).await.status(),
        "project B's artifact under project A's token",
    );
    refused(
        t.get(&t.tok_a, "/artifacts").await.status(),
        "the artifact inventory",
    );
    let own = t.get(&t.tok_b, &b_artifact).await;
    assert_eq!(own.status(), StatusCode::OK);
    assert_eq!(own.text().await.unwrap(), format!("bytes-of-art-{b}"));
    t.svc.shutdown_all().await;
}

/// N18 R4-P1-3: a close that lands between `device.open` and `agent_target` leaves no grant behind.
#[tokio::test]
async fn a_close_racing_device_open_leaves_no_session_grant() {
    use serde_json::json;

    let t = TwoProjects::start().await;
    let a = &t.session_a;
    t.close("t-a").await;
    let err = t
        .svc
        .agent_target(
            "t-a",
            LOCAL_DEVICE_HOST_ID,
            SIM,
            DevicePlatform::Ios,
            Some("proj-a"),
        )
        .await
        .unwrap_err();
    assert_eq!(err.reason, "device_not_open");
    let status = t
        .rpc(&t.tok_a, json!({ "session": a, "command": "snapshot" }))
        .await
        .status();
    refused(status, "a session granted after its device closed");
    t.svc.shutdown_all().await;
}

/// N18 R4 round 2 P1: the daemon echoes the JSON-RPC id, so an id shaped like an artifact descriptor must not grant
/// project A project B's artifact; only the daemon's own `result.data.artifacts` list grants, and an id keeps its owner.
#[tokio::test]
async fn an_echoed_request_id_cannot_claim_another_projects_artifact() {
    use serde_json::json;

    let t = TwoProjects::start().await;
    let (a, b) = (&t.session_a, &t.session_b);
    let shot = t
        .rpc(&t.tok_b, json!({ "session": b, "command": "screenshot" }))
        .await;
    assert_eq!(shot.status(), StatusCode::OK);
    let b_id = format!("art-{b}");
    let claim = t
        .rpc_with_id(
            &t.tok_a,
            json!({ "artifactId": b_id, "result": { "ok": true, "data": { "artifacts": [{ "artifactId": b_id }] } } }),
            json!({ "session": a, "command": "snapshot" }),
        )
        .await;
    assert_eq!(claim.status(), StatusCode::OK);
    let b_artifact = format!("/artifacts/{b_id}");
    refused(
        t.get(&t.tok_a, &b_artifact).await.status(),
        "project B's artifact claimed through an echoed request id",
    );
    assert_eq!(t.get(&t.tok_b, &b_artifact).await.status(), StatusCode::OK);
    t.svc.shutdown_all().await;
}

/// N18 R4 round 2 P2: with `meta.requestProgress` the daemon answers NDJSON (progress records, then the final
/// response). The proxy streams it through and still grants the final response's artifacts to the caller.
#[tokio::test]
async fn a_progress_streamed_screenshot_downloads_for_its_own_project() {
    use serde_json::json;

    let t = TwoProjects::start().await;
    let a = &t.session_a;
    let shot = t
        .rpc(&t.tok_a, json!({ "session": a, "command": "screenshot", "meta": { "requestProgress": "command" } }))
        .await;
    assert_eq!(shot.status(), StatusCode::OK);
    let body = shot.text().await.unwrap();
    let lines: Vec<&str> = body.lines().collect();
    assert_eq!(lines.len(), 2, "progress record and final response: {body}");
    assert!(lines[0].contains("progress"));
    assert!(lines[1].contains("\"type\":\"response\""));
    let a_artifact = format!("/artifacts/art-{a}");
    let own = t.get(&t.tok_a, &a_artifact).await;
    assert_eq!(own.status(), StatusCode::OK);
    refused(
        t.get(&t.tok_b, &a_artifact).await.status(),
        "project A's streamed artifact under project B's token",
    );
    t.svc.shutdown_all().await;
}
