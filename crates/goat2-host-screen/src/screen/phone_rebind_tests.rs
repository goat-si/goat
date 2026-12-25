//! `screen.phone(id)` while the phone's USB connection flickers. The sidecar is a socket that answers each listing from
//! a script, and the clock is virtual, so nothing here sleeps.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::ThreadId;
use goat2_phone::Goat2PhoneAdapter;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::time::Instant;

use super::*;

const PHONE: &str = "R3CT00FAKE";
const SIMULATOR: &str = "3F2504E0-4F89-41D3-9A0C-0305E82C3301";
const THREAD: &str = "t-usb";
const PLENTY: Duration = Duration::from_secs(60);

/// What the sidecar lists for the phone: nothing, or a row with the adb state it appends to the transport.
#[derive(Clone, Copy)]
enum Row {
    Absent,
    Ready,
    State(&'static str),
    /// An unauthorized phone next to a simulator that is ready.
    UnauthorizedBesideSimulator,
    /// The sidecar never answers.
    Hangs,
}

fn devices(row: Row) -> Value {
    let transport = match row {
        Row::Absent | Row::Hangs => return json!([]),
        Row::Ready => "adb_smart_socket_usb".to_owned(),
        Row::State(state) => format!("adb_smart_socket_usb:{state}"),
        Row::UnauthorizedBesideSimulator => {
            let mut both = devices(Row::State("unauthorized"));
            both.as_array_mut().unwrap().push(json!({
                "deviceId": SIMULATOR, "hostId": "local", "platform": "ios_simulator",
                "name": "iPhone", "osVersion": "27", "transport": "simulator", "locked": null,
                "orientation": "portrait", "scaleFactor": 3.0
            }));
            return both;
        }
    };
    json!([{
        "deviceId": PHONE, "hostId": "local", "platform": "physical_android",
        "name": "SM_F936N", "osVersion": "16", "transport": transport, "locked": null,
        "orientation": "portrait", "scaleFactor": 1.0
    }])
}

struct Sidecar {
    listings: Arc<Mutex<usize>>,
    releases: Arc<Mutex<usize>>,
    relisted: Arc<Mutex<Vec<String>>>,
    server: tokio::task::JoinHandle<()>,
    engine: Goat2PhoneEngine,
    _dir: tempfile::TempDir,
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// The host knows the phone, or does not.
struct Policy {
    expected: bool,
    relisted: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl PhoneAccessPolicy for Policy {
    async fn check_readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
        PhoneReadiness::Ready
    }
    async fn check_mutation(&self, _thread: &ThreadId, _device_id: &str) -> PhoneAccessDecision {
        PhoneAccessDecision::Allowed
    }
    async fn expects_android_phone(&self, device_id: &str) -> bool {
        self.expected && device_id == PHONE
    }
    async fn ensure_android_phone_listed(&self, device_id: &str) {
        self.relisted.lock().unwrap().push(device_id.to_owned());
    }
}

/// Answers the listings in order and repeats the last one.
fn sidecar(expected: bool, script: &[Row]) -> Sidecar {
    let mut script: VecDeque<Row> = script.iter().copied().collect();
    sidecar_with(expected, Duration::ZERO, move || {
        if script.len() > 1 {
            script.pop_front().unwrap()
        } else {
            script[0]
        }
    })
}

/// Answers each listing with `next` after `latency` on the virtual clock.
fn sidecar_with(
    expected: bool,
    latency: Duration,
    mut next: impl FnMut() -> Row + Send + 'static,
) -> Sidecar {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("usb.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let listings = Arc::new(Mutex::new(0));
    let releases = Arc::new(Mutex::new(0));
    let (listed, released) = (listings.clone(), releases.clone());
    let server = tokio::spawn(async move {
        let mut hung = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            let read = BufReader::new(read_half).read_line(&mut line).await;
            if read.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let result = match req["method"].as_str().unwrap_or("") {
                "list_devices" | "refresh_devices" => {
                    *listed.lock().unwrap() += 1;
                    tokio::time::advance(latency).await;
                    let row = next();
                    if matches!(row, Row::Hangs) {
                        hung.push(write_half);
                        continue;
                    }
                    json!({ "devices": devices(row) })
                }
                "control" if req["params"]["action"] == "status" => json!({
                    "deviceId": PHONE, "allowControl": true, "paused": false,
                    "owner": format!("screen-cell:{THREAD}"), "controlEpoch": 9
                }),
                "control" => {
                    *released.lock().unwrap() += 1;
                    json!({ "controlEpoch": 10 })
                }
                _ => json!({}),
            };
            let mut out = json!({ "id": req["id"], "ok": true, "result": result }).to_string();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });
    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
    let relisted = Arc::new(Mutex::new(Vec::new()));
    let policy = Arc::new(Policy {
        expected,
        relisted: relisted.clone(),
    });
    Sidecar {
        listings,
        releases,
        server,
        relisted,
        engine: Goat2PhoneEngine::with_access_policy(adapter, policy),
        _dir: dir,
    }
}

impl Sidecar {
    fn listings(&self) -> usize {
        *self.listings.lock().unwrap()
    }
    fn releases(&self) -> usize {
        *self.releases.lock().unwrap()
    }
    async fn bind(&self, id: &str, cell_left: Duration) -> Result<PhoneReply, PhoneError> {
        let ctx = PhoneCallCtx {
            thread: ThreadId::new(THREAD),
            run_id: RunId::new("run-usb"),
            turn_id: "turn-1".to_owned(),
            cell_id: "cell-1".to_owned(),
            call_id: 1,
            binding: None,
            target_ref: None,
            limits: AppLimits::default(),
            deadline: Instant::now() + cell_left,
            secret_requests: None,
            cursor_batch_hook: None,
            upload_roots: Default::default(),
        };
        self.engine
            .call(ctx, PhoneMethod::PhoneBind, json!({ "deviceId": id }))
            .await
    }
}

/// The first two listings are the bind's own list and refresh. The phone is absent, then offline, then back.
#[tokio::test(start_paused = true)]
async fn a_bind_succeeds_when_the_phone_comes_back_on_the_third_try() {
    let s = sidecar(
        true,
        &[Row::Absent, Row::Absent, Row::State("offline"), Row::Ready],
    );
    let started = Instant::now();
    let bound = s.bind(PHONE, PLENTY).await.expect("the phone came back");
    assert_eq!(bound.value["deviceId"], json!(PHONE));
    assert_eq!(
        bound.value["device"]["transport"],
        json!("adb_smart_socket_usb"),
        "the row that is ready is bound"
    );
    assert_eq!(bound.value["controlEpoch"], json!(9), "the lease is kept");
    assert_eq!(s.listings(), 4);
    assert_eq!(s.releases(), 0);
    assert_eq!(*s.relisted.lock().unwrap(), [PHONE]);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn the_android_prefix_names_the_same_phone() {
    let s = sidecar(true, &[Row::Absent, Row::Absent, Row::Ready]);
    let bound = s.bind(&format!("android:{PHONE}"), PLENTY).await.unwrap();
    assert_eq!(bound.value["deviceId"], json!(PHONE));
}

#[tokio::test(start_paused = true)]
async fn an_id_nobody_knows_is_refused_at_once() {
    let s = sidecar(false, &[Row::Absent]);
    let started = Instant::now();
    let err = s.bind("NOPE1", PLENTY).await.unwrap_err();
    assert_eq!(err.code(), "device_not_found");
    assert_eq!(s.listings(), 2);
    assert_eq!(started.elapsed(), Duration::ZERO);
}

/// A phone that stays away is refused inside the budget, and only then loses this thread's lease.
#[tokio::test(start_paused = true)]
async fn an_unplugged_phone_is_refused_after_the_wait() {
    let s = sidecar(true, &[Row::Absent]);
    let started = Instant::now();
    let err = s.bind(PHONE, PLENTY).await.unwrap_err();
    assert_eq!(err.code(), "device_not_found");
    assert!(err.message().contains("was released"), "{}", err.message());
    assert_eq!(s.releases(), 1);
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(2) && waited <= Duration::from_secs(3),
        "{waited:?}"
    );
}

/// adb still names the phone, so the wait needs no other reason, and the lease stays.
#[tokio::test(start_paused = true)]
async fn a_phone_that_stays_offline_is_not_bound_and_keeps_its_lease() {
    let s = sidecar(false, &[Row::State("offline")]);
    let err = s.bind(PHONE, PLENTY).await.unwrap_err();
    assert_eq!(err.code(), "device_not_found");
    assert!(err.message().contains("offline"), "{}", err.message());
    assert_eq!(s.releases(), 0);
    assert!(s.listings() > 2);
}

#[tokio::test(start_paused = true)]
async fn an_unauthorized_phone_says_what_the_person_has_to_do() {
    let s = sidecar(false, &[Row::State("unauthorized")]);
    let started = Instant::now();
    let err = s.bind(PHONE, PLENTY).await.unwrap_err();
    assert_eq!(err.code(), "device_unauthorized");
    assert!(
        err.next_step()
            .unwrap_or_default()
            .contains("Allow USB debugging")
    );
    assert_eq!(started.elapsed(), Duration::ZERO);

    // A phone the host knows may only be waiting for adb's key exchange.
    let known = sidecar(true, &[Row::State("unauthorized"), Row::Ready]);
    known.bind(PHONE, PLENTY).await.expect("trusted again");
}

/// The refusal reaches the agent before its cell ends.
#[tokio::test(start_paused = true)]
async fn the_wait_ends_before_the_cell_does() {
    let s = sidecar(true, &[Row::Absent]);
    let left = Duration::from_millis(1_200);
    let started = Instant::now();
    let err = s.bind(PHONE, left).await.unwrap_err();
    assert_eq!(err.code(), "device_not_found");
    assert!(started.elapsed() < left, "{:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_bind_stops_listing() {
    let s = sidecar(true, &[Row::Absent]);
    let cancelled = tokio::time::timeout(Duration::from_millis(250), s.bind(PHONE, PLENTY)).await;
    assert!(cancelled.is_err());
    let listings = s.listings();
    tokio::time::advance(Duration::from_secs(5)).await;
    assert_eq!(s.listings(), listings);
    assert_eq!(s.releases(), 0);
}

/// `screen.phone()` without an id does not bind a phone it cannot use either.
#[tokio::test(start_paused = true)]
async fn a_bind_without_an_id_reads_the_adb_state_too() {
    let s = sidecar(false, &[Row::State("unauthorized")]);
    let err = s.bind("auto", PLENTY).await.unwrap_err();
    assert_eq!(err.code(), "device_unauthorized");

    let s = sidecar(
        false,
        &[Row::State("offline"), Row::State("offline"), Row::Ready],
    );
    let bound = s.bind("auto", PLENTY).await.expect("the phone came back");
    assert_eq!(
        bound.value["device"]["transport"],
        json!("adb_smart_socket_usb")
    );
}

/// Slow listings use up the budget; the last look still happens near its end.
#[tokio::test(start_paused = true)]
async fn slow_listings_do_not_skip_the_last_look() {
    let started = Instant::now();
    let s = sidecar_with(true, Duration::from_millis(120), move || {
        if started.elapsed() >= Duration::from_millis(2_700) {
            Row::Ready
        } else {
            Row::Absent
        }
    });
    s.bind(PHONE, PLENTY)
        .await
        .expect("the fifth look finds the phone");
    assert!(started.elapsed() <= Duration::from_millis(3_300));
}

/// A look that never answers proves nothing, so the lease stays, and the refusal does not ask the sidecar again.
#[tokio::test(start_paused = true)]
async fn a_look_that_hangs_ends_with_the_budget_and_keeps_the_lease() {
    let s = sidecar(true, &[Row::Absent, Row::Absent, Row::Absent, Row::Hangs]);
    let started = Instant::now();
    let err = s.bind(PHONE, PLENTY).await.unwrap_err();
    assert_eq!(err.code(), "device_not_found");
    assert_eq!(s.releases(), 0);
    assert!(
        started.elapsed() <= Duration::from_millis(3_100),
        "{:?}",
        started.elapsed()
    );
}

/// Without an id, a simulator that is ready wins over a phone that cannot be used.
#[tokio::test(start_paused = true)]
async fn a_bind_without_an_id_prefers_a_device_that_is_ready() {
    let s = sidecar(false, &[Row::UnauthorizedBesideSimulator]);
    let bound = s.bind("auto", PLENTY).await.unwrap();
    assert_eq!(bound.value["deviceId"], json!(SIMULATOR));
}
