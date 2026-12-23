//! Hub, Simulator and Android failures that happen outside GOAT: a crashed hub, a reused emulator port, phones adb
//! cannot use yet, a failed adb listing, a Simulator shut down elsewhere, and what each writes to the host log.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::routing::get;
use futures_util::StreamExt;

use super::android_adb::{
    AdbDeviceState, AdbTransportKind, parse_adb_devices_l, valid_serial,
    validate_adb_disconnect_target,
};
use super::log_capture::LogCapture;
use super::mjpeg::WebRtcPeerRegistry;
use super::operations::{list_devices_with_avds, validate_udid};
use super::proxy::{MediaTicketStore, router_with_state};
use super::proxy_tests::{FixedOriginHost, proxy_state, spawn_router};
use super::test_support::{
    FakeDeviceHost, FakeHubDevice, disable_device_support, enable_device_support,
};
use super::{
    DeviceCloseInput, DeviceOpenInput, DevicePlatform, DeviceService, DeviceServiceState,
    LOCAL_DEVICE_HOST_ID, PhoneEngineBridge,
};

const SIM: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
const EMU: &str = "emulator-5554";
const PHONE: &str = "R5CT12345AB";
const SPACED: &str = "adb-R5CT1-AbC (2)._adb-tls-connect._tcp";
const THREAD: &str = "t-resilience";

struct Fixture {
    svc: Arc<DeviceService>,
    fake: Arc<FakeDeviceHost>,
    _tmp: tempfile::TempDir,
}

async fn fixture(fake: Arc<FakeDeviceHost>) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui-secret".into(), fake.clone());
    enable_device_support(&svc, true).await;
    Fixture {
        svc,
        fake,
        _tmp: tmp,
    }
}

impl Fixture {
    async fn open(&self, device_id: &str, platform: DevicePlatform) {
        self.svc
            .open(DeviceOpenInput {
                thread_id: THREAD.to_owned(),
                host_id: None,
                device_id: device_id.to_owned(),
                platform,
                boot: Some(true),
            })
            .await
            .unwrap();
    }

    async fn close_with_shutdown(&self) -> Result<(), super::DeviceError> {
        self.svc
            .close(DeviceCloseInput {
                thread_id: THREAD.to_owned(),
                host_id: None,
                device_id: Some(EMU.to_owned()),
                shutdown: Some(true),
            })
            .await
    }

    async fn list(&self) -> DeviceServiceState {
        self.svc.list(false, None).await.unwrap()
    }

    async fn router(&self) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let state = proxy_state(
            &self.svc,
            &MediaTicketStore::default(),
            &WebRtcPeerRegistry::new(),
        );
        spawn_router(router_with_state(state)).await
    }
}

async fn hub_get(addr: std::net::SocketAddr, path_and_query: &str) -> reqwest::Response {
    reqwest::Client::new()
        .get(format!("http://{addr}/api/device-hub{path_and_query}"))
        .header(AUTHORIZATION, "Bearer ui-secret")
        .send()
        .await
        .unwrap()
}

fn listed(state: &DeviceServiceState, id: &str) -> bool {
    state.devices.iter().any(|d| d.id == id)
}

fn incomplete(state: &DeviceServiceState) -> Option<Vec<DevicePlatform>> {
    state.host_statuses[LOCAL_DEVICE_HOST_ID]
        .incomplete_platforms
        .clone()
}

// B1: a hub that exited is started again for an open session.

#[tokio::test]
async fn b1_a_crashed_hub_restarts_once_for_an_open_session() {
    let f = fixture(FakeDeviceHost::new(vec![
        FakeHubDevice::ios(SIM, "iPhone").booted(),
    ]))
    .await;
    f.open(SIM, DevicePlatform::Ios).await;
    let attaches = f.fake.hub().log().attaches.len();
    let (addr, server) = f.router().await;
    f.fake.crash_hub().await;

    let answers =
        futures_util::future::join_all((0..4).map(|_| hub_get(addr, "/api/devices"))).await;
    for answer in answers {
        assert_eq!(answer.status(), StatusCode::OK);
    }
    assert_eq!(
        f.fake.hub_starts(),
        2,
        "concurrent requests share one restart"
    );
    assert_eq!(
        f.fake.hub().log().attaches.len(),
        attaches + 1,
        "the open Simulator's stream is attached to the new hub"
    );
    server.abort();
}

#[tokio::test]
async fn b1_a_hub_that_cannot_start_is_not_tried_again_for_every_request() {
    let f = fixture(FakeDeviceHost::new(vec![
        FakeHubDevice::ios(SIM, "iPhone").booted(),
    ]))
    .await;
    f.open(SIM, DevicePlatform::Ios).await;
    let (addr, server) = f.router().await;
    f.fake.crash_hub().await;
    f.fake.fail_hub_starts(true);
    let before = f.fake.hub_start_attempts();

    let answers =
        futures_util::future::join_all((0..4).map(|_| hub_get(addr, "/api/devices"))).await;
    for answer in answers {
        assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    for _ in 0..3 {
        let answer = hub_get(addr, "/api/devices").await;
        assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    assert_eq!(f.fake.hub_start_attempts(), before + 1);
    server.abort();
}

#[tokio::test]
async fn b1_a_crashed_hub_stays_down_without_a_session_or_with_device_support_off() {
    let f = fixture(FakeDeviceHost::new(vec![
        FakeHubDevice::ios(SIM, "iPhone").booted(),
    ]))
    .await;
    let (addr, server) = f.router().await;
    f.fake.crash_hub().await;
    let answer = hub_get(addr, "/api/devices").await;
    assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(f.fake.hub_starts(), 1, "no session is open");

    f.open(SIM, DevicePlatform::Ios).await;
    let starts = f.fake.hub_starts();
    disable_device_support(&f.svc).await;
    let answer = hub_get(addr, "/api/devices").await;
    assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(f.fake.hub_starts(), starts, "device support is off");
    server.abort();
}

// B5: an emulator session belongs to its AVD, not to whatever runs on its port later.

#[derive(Default)]
struct ReleaseRecorder(Mutex<Vec<(String, String)>>);

#[async_trait::async_trait]
impl PhoneEngineBridge for ReleaseRecorder {
    fn is_emergency_stopped(&self) -> bool {
        false
    }
    fn is_device_stopped(&self, _device_id: &str) -> bool {
        false
    }
    async fn resume_device(&self, _device_id: &str) {}
    async fn resume_all(&self) {}
    async fn release_thread_control(&self, device_id: &str, thread_id: &str) {
        self.0
            .lock()
            .unwrap()
            .push((device_id.to_owned(), thread_id.to_owned()));
    }
}

async fn emulator_fixture() -> Fixture {
    let f = fixture(FakeDeviceHost::with_android(vec![FakeHubDevice::android(
        "goat-dev", "goat-dev",
    )]))
    .await;
    f.open("goat-dev", DevicePlatform::Android).await;
    f
}

#[tokio::test]
async fn b5_a_reused_emulator_port_ends_the_session_and_its_control() {
    let f = emulator_fixture().await;
    let released = Arc::new(ReleaseRecorder::default());
    f.svc.attach_phone_bridge(released.clone());

    assert!(f.fake.hub().rename_device(EMU, "someone-elses"));
    let state = f.list().await;
    assert!(state.sessions.is_empty(), "{:?}", state.sessions);
    assert_eq!(
        *released.0.lock().unwrap(),
        vec![(EMU.to_owned(), THREAD.to_owned())]
    );
    assert_eq!(
        f.svc.resolve_device_alias(LOCAL_DEVICE_HOST_ID, "goat-dev"),
        "goat-dev",
        "the old AVD name no longer leads to the new emulator"
    );
    // GOAT booted the old emulator, not this one.
    f.svc.shutdown_device(None, EMU).await.unwrap_err();
    assert!(f.fake.hub().log().shutdowns.is_empty());
}

#[tokio::test]
async fn b5_close_never_shuts_down_an_emulator_that_took_over_the_port_unnoticed() {
    let f = emulator_fixture().await;
    // No listing runs between the swap and the close.
    assert!(f.fake.hub().rename_device(EMU, "someone-elses"));
    f.close_with_shutdown().await.unwrap();
    assert!(f.fake.hub().log().shutdowns.is_empty());
    assert!(f.svc.sessions_for_thread(THREAD).await.is_empty());

    let f = emulator_fixture().await;
    assert!(f.fake.hub().rename_device(EMU, "someone-elses"));
    let err = f.svc.shutdown_device_explicit(None, EMU).await.unwrap_err();
    assert_eq!(err.reason, "emulator_replaced");
    assert!(f.fake.hub().log().shutdowns.is_empty());
}

#[tokio::test]
async fn b5_a_name_that_is_missing_for_the_moment_keeps_the_session() {
    let f = emulator_fixture().await;
    assert!(f.fake.hub().rename_device(EMU, EMU));
    f.fake.android().hide_avd_names(true);
    assert_eq!(f.list().await.sessions.len(), 1);
    let err = f.close_with_shutdown().await.unwrap_err();
    assert!(err.retryable, "{err:?}");
    assert!(
        f.fake.hub().log().shutdowns.is_empty(),
        "an emulator that cannot be identified is not shut down"
    );
    assert_eq!(f.svc.sessions_for_thread(THREAD).await.len(), 1);

    assert!(f.fake.hub().rename_device(EMU, "goat-dev"));
    f.fake.android().hide_avd_names(false);
    assert_eq!(f.list().await.sessions.len(), 1);
    f.close_with_shutdown().await.unwrap();
    assert_eq!(f.fake.hub().log().shutdowns, vec![EMU.to_owned()]);

    // The remembered name outlives the gap: another AVD after it still ends the session.
    let f = emulator_fixture().await;
    assert!(f.fake.hub().rename_device(EMU, EMU));
    assert_eq!(f.list().await.sessions.len(), 1);
    assert!(f.fake.hub().rename_device(EMU, "someone-elses"));
    assert!(f.list().await.sessions.is_empty());
}

#[tokio::test]
async fn b5_close_with_shutdown_accepts_an_emulator_that_already_left_adb() {
    let f = emulator_fixture().await;
    f.fake.android().hide_avd_names(true);
    f.fake
        .android()
        .set_adb_output("List of devices attached\n");
    f.close_with_shutdown().await.unwrap();
    assert!(f.fake.hub().log().shutdowns.is_empty());
    assert!(f.svc.sessions_for_thread(THREAD).await.is_empty());
}

// B6 to B8: what adb says about phones, and what a failed listing may remove.

fn phone() -> FakeHubDevice {
    FakeHubDevice::android(PHONE, "Phone").booted().physical()
}

#[tokio::test]
async fn b6_unauthorized_and_offline_phones_are_explained_when_the_hub_is_silent() {
    let f = fixture(FakeDeviceHost::with_android(vec![phone()])).await;
    f.fake.android().set_adb_output(&format!(
        "List of devices attached\n{PHONE} device\nR5CTLOCKED unauthorized usb:1\n10.0.0.2:5555 offline\n"
    ));
    let reads = f.fake.android().adb_reads();
    let state = f.list().await;
    assert_eq!(
        f.fake.android().adb_reads(),
        reads + 1,
        "one adb read per listing"
    );
    let detail = state.host_status_detail.clone().unwrap_or_default();
    assert!(detail.contains("R5CTLOCKED is unauthorized"), "{detail}");
    assert!(detail.contains("10.0.0.2:5555 is offline"), "{detail}");
    assert!(listed(&state, PHONE));
    assert_eq!(incomplete(&state), None);

    f.fake.hub().fail_android_list(true);
    let reads = f.fake.android().adb_reads();
    let state = f.list().await;
    assert_eq!(
        f.fake.android().adb_reads(),
        reads + 1,
        "one read here as well"
    );
    let detail = state.host_status_detail.unwrap_or_default();
    assert_eq!(detail.matches("is unauthorized").count(), 1, "{detail}");
}

#[test]
fn b7_adb_serials_with_a_space_are_read_whole() {
    let entries = parse_adb_devices_l(&format!(
        "List of devices attached\n{SPACED} device product:p model:m transport_id:3\n{SPACED}\toffline\n{SPACED} unauthorized\nR5CT1 device usb:1\nweird recovery\nR5CT2 no permissions (missing udev rules); see [url]\n"
    ));
    let read: Vec<_> = entries
        .iter()
        .map(|e| (e.serial.as_str(), e.state.clone()))
        .collect();
    assert_eq!(
        read,
        vec![
            (SPACED, AdbDeviceState::Device),
            (SPACED, AdbDeviceState::Offline),
            (SPACED, AdbDeviceState::Unauthorized),
            ("R5CT1", AdbDeviceState::Device),
            ("weird", AdbDeviceState::Other("recovery".to_owned())),
            ("R5CT2", AdbDeviceState::Other("no".to_owned())),
        ]
    );
    assert_eq!(entries[0].transport, AdbTransportKind::Tcp);
    assert_eq!(entries[0].model.as_deref(), Some("m"));
}

#[test]
fn b7_validation_accepts_only_the_exact_spaced_mdns_name() {
    validate_udid(SPACED).unwrap();
    assert!(valid_serial(SPACED));
    assert_eq!(validate_adb_disconnect_target(SPACED).unwrap(), SPACED);
    for bad in [
        "adb-R5CT1-AbC  (2)._adb-tls-connect._tcp",
        "adb-R5CT1-AbC (2) ._adb-tls-connect._tcp",
        "adb-R5CT1-AbC (x)._adb-tls-connect._tcp",
        "adb-R5CT1-AbC ()._adb-tls-connect._tcp",
        "adb-R5CT1-AbC (2;id)._adb-tls-connect._tcp",
        "adb-R5CT1-AbC (2)",
        "adb-R5CT1-AbC (2)._adb-tls-connect._tcp;id",
        "adb-R5CT1-AbC (2)._adb-tls-connect._tcp extra",
        "adb-$(id)-AbC (2)._adb-tls-connect._tcp",
        "adb-R5CT1`id`-AbC (2)._adb-tls-connect._tcp",
        "adb-R5CT1 (2)._adb-tls-connect._tcp",
        "adb-- (2)._adb-tls-connect._tcp",
        "adb-R5 CT1-AbC (2)._adb-tls-connect._tcp",
        "adb-R5..CT1-AbC (2)._adb-tls-connect._tcp",
        "-R5CT1-AbC (2)._adb-tls-connect._tcp",
        "phone (2)._adb-tls-connect._tcp",
    ] {
        assert!(validate_udid(bad).is_err(), "{bad}");
        assert!(validate_adb_disconnect_target(bad).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn b7_a_phone_the_hub_cannot_stream_gets_a_note() {
    let f = fixture(FakeDeviceHost::with_android(vec![])).await;
    f.fake
        .android()
        .set_adb_output(&format!("List of devices attached\n{SPACED} device\n"));
    let detail = f.list().await.host_status_detail.unwrap_or_default();
    assert!(detail.contains(SPACED), "{detail}");

    // Listed by the hub under its whole name: nothing to explain.
    f.fake
        .hub()
        .add_device(FakeHubDevice::android(SPACED, "Phone").booted().physical());
    let state = f.list().await;
    assert!(listed(&state, SPACED));
    assert_eq!(state.host_status_detail, None);
}

#[tokio::test]
async fn b8_a_failed_adb_listing_keeps_android_rows_and_grants() {
    let f = fixture(FakeDeviceHost::with_android(vec![phone()])).await;
    let key = (LOCAL_DEVICE_HOST_ID.to_owned(), PHONE.to_owned());
    f.svc
        .inner
        .lock()
        .unwrap()
        .android_control_grants
        .insert(key.clone(), None);
    f.fake.hub().fail_android_list(true);
    f.fake.android().fail_adb();
    let state = f.list().await;
    assert!(listed(&state, PHONE));
    assert_eq!(incomplete(&state), Some(vec![DevicePlatform::Android]));
    assert!(
        f.svc
            .inner
            .lock()
            .unwrap()
            .android_control_grants
            .contains_key(&key)
    );

    // A listing that works and finds nothing still removes the phone.
    f.fake
        .android()
        .set_adb_output("List of devices attached\n");
    let state = f.list().await;
    assert!(!listed(&state, PHONE));
    assert_eq!(incomplete(&state), None);
    assert!(
        f.svc
            .inner
            .lock()
            .unwrap()
            .android_control_grants
            .is_empty()
    );
}

#[tokio::test]
async fn b8_a_failed_adb_note_read_does_not_replace_the_hubs_own_list() {
    let f = fixture(FakeDeviceHost::with_android(vec![phone()])).await;
    f.fake.android().fail_adb();
    f.fake
        .hub()
        .add_device(FakeHubDevice::android("R5CTNEW", "New").booted().physical());
    f.fake.hub().remove_device(PHONE);
    let state = f.list().await;
    assert!(listed(&state, "R5CTNEW") && !listed(&state, PHONE));
    assert_eq!(incomplete(&state), None);
}

#[tokio::test]
async fn b8_an_avd_only_failure_does_not_hide_working_phones() {
    let f = fixture(FakeDeviceHost::with_android(vec![phone()])).await;
    f.fake.hub().fail_android_list(true);
    f.fake.android().fail_avds();
    let origin = f.svc.hub_origin().await.unwrap();
    let result = list_devices_with_avds(
        &reqwest::Client::new(),
        &origin,
        LOCAL_DEVICE_HOST_ID,
        true,
        true,
        true,
        f.fake.android(),
    )
    .await
    .unwrap();
    assert!(result.devices.iter().any(|d| d.id == PHONE));
    assert!(result.incomplete_platforms.is_empty());
    assert!(result.android_discovery_incomplete);
}

// B9: a Simulator shut down from Xcode or simctl.

#[tokio::test]
async fn b9_a_simulator_shut_down_outside_goat_is_noticed_only_while_its_session_is_open() {
    let f = fixture(FakeDeviceHost::new(vec![
        FakeHubDevice::ios(SIM, "iPhone").booted(),
    ]))
    .await;
    let _client = f.svc.subscribe();
    let mut last = None;
    for _ in 0..2 {
        assert!(!f.svc.presence_tick(&mut last).await);
    }
    assert_eq!(f.fake.simctl_reads(), 0, "no session, no simctl");

    f.open(SIM, DevicePlatform::Ios).await;
    assert!(!f.svc.presence_tick(&mut last).await, "still running");
    assert_eq!(f.fake.simctl_reads(), 1);

    assert!(f.fake.hub().simulate_external_simulator_shutdown(SIM));
    assert!(f.svc.presence_tick(&mut last).await);
    let state = f.svc.state().await;
    assert!(state.devices.iter().any(|d| d.id == SIM && !d.booted));
    assert!(!f.svc.presence_tick(&mut last).await, "listed once");
    assert_eq!(
        f.fake.simctl_reads(),
        2,
        "a stopped Simulator is not asked about"
    );
}

// B10: one warning per failure, without anything that identifies a device or opens a door.

const SECRET_QUERY: &str = "?device=SECRET-DEVICE&hostId=local&token=SECRET-TOKEN";

fn assert_one_safe_warning(log: &LogCapture, message: &str, fields: &[&str], addr: &str) {
    let lines = log.warnings_with(message);
    assert_eq!(lines.len(), 1, "{message}: {lines:?}");
    for field in fields {
        assert!(lines[0].contains(field), "{field} missing: {}", lines[0]);
    }
    for secret in ["SECRET", "ui-secret", "127.0.0.1", "http", "?", addr] {
        assert!(!lines[0].contains(secret), "{secret} leaked: {}", lines[0]);
    }
}

#[tokio::test]
async fn b10_hub_failures_seen_by_the_proxy_are_logged_once_each() {
    let log = LogCapture::start();
    // The body breaks only once the client has read its first part.
    let first_part_read = Arc::new(tokio::sync::Notify::new());
    let break_body = first_part_read.clone();
    let hub = Router::new()
        .route(
            "/api/devices",
            get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "SECRET-BODY") }),
        )
        .route(
            "/vendor/serve-emu/health",
            get(move || async move {
                let broken = futures_util::stream::once(async move {
                    break_body.notified().await;
                    Err(std::io::Error::other("SECRET-CAUSE"))
                });
                Body::from_stream(
                    futures_util::stream::iter([Ok(Bytes::from_static(b"part"))]).chain(broken),
                )
            }),
        );
    let (hub_addr, hub_task) = spawn_router(hub).await;
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(
        tmp.path().to_path_buf(),
        "ui-secret".into(),
        Arc::new(FixedOriginHost {
            origin: format!("http://{hub_addr}"),
            inner: FakeDeviceHost::new(vec![]),
        }),
    );
    let tickets = MediaTicketStore::default();
    let state = proxy_state(&svc, &tickets, &WebRtcPeerRegistry::new());
    let (addr, server) = spawn_router(router_with_state(state)).await;
    let hub_addr = hub_addr.port().to_string();

    for _ in 0..3 {
        let answer = hub_get(addr, &format!("/api/devices{SECRET_QUERY}")).await;
        assert_eq!(answer.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let mut answer = hub_get(addr, &format!("/vendor/serve-emu/health{SECRET_QUERY}")).await;
        assert_eq!(answer.chunk().await.unwrap().as_deref(), Some(&b"part"[..]));
        first_part_read.notify_one();
        assert!(answer.bytes().await.is_err(), "the body breaks");
        let ticket = tickets.mint(None).unwrap().ticket;
        let (mut ws, _) = tokio_tungstenite::connect_async(format!(
            "ws://{addr}/api/device-hub/vendor/serve-sim/helper/ws{SECRET_QUERY}&wsTicket={ticket}"
        ))
        .await
        .unwrap();
        while tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("the proxy closes the socket")
            .is_some_and(|msg| msg.is_ok())
        {}
        assert!(!log.warnings().join("\n").contains(&ticket));
    }
    assert_one_safe_warning(
        &log,
        "device hub answered with an error",
        &["route=devices", "status=500"],
        &hub_addr,
    );
    assert_one_safe_warning(
        &log,
        "device hub stream broke off",
        &["route=emulator_health", "status=200"],
        &hub_addr,
    );
    assert_one_safe_warning(
        &log,
        "device hub WebSocket connection failed",
        &["route=simulator_socket", "status=404"],
        &hub_addr,
    );
    server.abort();
    hub_task.abort();
}

#[tokio::test]
async fn b10_requests_to_a_hub_that_is_gone_are_logged_once() {
    let log = LogCapture::start();
    let f = fixture(FakeDeviceHost::new(vec![])).await;
    let (addr, server) = f.router().await;
    f.fake.crash_hub().await;
    for _ in 0..3 {
        let answer = hub_get(addr, &format!("/api/devices{SECRET_QUERY}")).await;
        assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    assert_one_safe_warning(
        &log,
        "device hub is not running",
        &["route=devices", "status=503"],
        "SECRET",
    );
    server.abort();
}
