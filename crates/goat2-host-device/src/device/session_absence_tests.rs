//! Sessions of devices that went away: a simulator or emulator closed outside GOAT, an unplugged phone.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
use super::{DeviceOpenInput, DevicePlatform, DevicePresence, DeviceService, PhoneEngineBridge};

const SIM: &str = "1111111A-2222-3333-4444-55555555555B";
const SIM_LOWER: &str = "1111111a-2222-3333-4444-55555555555b";
const OTHER_SIM: &str = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";
const EMULATOR: &str = "emulator-5554";
const PHONE: &str = "R5CT1ABC";

/// Records which thread's control of which device was released.
#[derive(Default)]
struct RecordingBridge {
    released: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl PhoneEngineBridge for RecordingBridge {
    fn is_emergency_stopped(&self) -> bool {
        false
    }
    fn is_device_stopped(&self, _device_id: &str) -> bool {
        false
    }
    async fn resume_device(&self, _device_id: &str) {}
    async fn resume_all(&self) {}
    async fn release_thread_control(&self, device_id: &str, thread_id: &str) {
        self.released
            .lock()
            .unwrap()
            .push((device_id.to_owned(), thread_id.to_owned()));
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    fake: Arc<FakeDeviceHost>,
    svc: Arc<DeviceService>,
    bridge: Arc<RecordingBridge>,
}

async fn fixture(devices: Vec<FakeHubDevice>) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeDeviceHost::with_android(devices);
    let svc = DeviceService::with_host(dir.path().to_path_buf(), "tok".into(), fake.clone());
    let bridge = Arc::new(RecordingBridge::default());
    svc.attach_phone_bridge(bridge.clone());
    enable_device_support(&svc, true).await;
    Fixture {
        _dir: dir,
        fake,
        svc,
        bridge,
    }
}

impl Fixture {
    async fn open(&self, thread: &str, device: &str, platform: DevicePlatform) {
        self.svc
            .open(DeviceOpenInput {
                thread_id: thread.to_owned(),
                host_id: None,
                device_id: device.to_owned(),
                platform,
                boot: Some(false),
            })
            .await
            .expect("open");
    }

    /// The open sessions after a listing, as `thread device`.
    async fn sessions_after_list(&self) -> Vec<String> {
        let state = self.svc.list(false, None).await.expect("list");
        let mut open: Vec<String> = state
            .sessions
            .iter()
            .map(|s| format!("{} {}", s.thread_id, s.device_id))
            .collect();
        open.sort();
        open
    }
}

fn sim(id: &str) -> FakeHubDevice {
    FakeHubDevice::ios(id, "iPhone").booted()
}

fn emulator() -> FakeHubDevice {
    FakeHubDevice::android(EMULATOR, "goat-dev").booted()
}

fn phone() -> FakeHubDevice {
    FakeHubDevice::android(PHONE, "Pixel 9").booted().physical()
}

#[tokio::test]
async fn a_simulator_closed_outside_goat_leaves_the_thread() {
    // Deleted, or only shut down: both end every thread's session, and only that device's.
    for deleted in [true, false] {
        let f = fixture(vec![sim(SIM), sim(OTHER_SIM)]).await;
        f.open("t1", SIM, DevicePlatform::Ios).await;
        f.open("t2", SIM, DevicePlatform::Ios).await;
        f.open("t1", OTHER_SIM, DevicePlatform::Ios).await;
        assert_eq!(f.sessions_after_list().await.len(), 3);
        assert!(f.fake.hub().remove_device(SIM));
        if !deleted {
            f.fake.hub().add_device(FakeHubDevice::ios(SIM, "iPhone"));
        }
        assert_eq!(
            f.sessions_after_list().await,
            [format!("t1 {OTHER_SIM}")],
            "deleted={deleted}"
        );
        let mut released = f.bridge.released.lock().unwrap().clone();
        released.sort();
        assert_eq!(
            released,
            [
                (SIM.to_owned(), "t1".to_owned()),
                (SIM.to_owned(), "t2".to_owned())
            ],
            "the normal close released each thread's control"
        );
        assert!(!f.svc.agent_releaser.has_pending(), "no credential is left");
        assert!(
            f.fake.hub().log().shutdowns.is_empty(),
            "a session that ends never powers a device off"
        );
    }
}

#[tokio::test]
async fn an_emulator_killed_outside_goat_leaves_the_thread() {
    let f = fixture(vec![emulator(), phone()]).await;
    f.open("t", EMULATOR, DevicePlatform::Android).await;
    f.open("t", PHONE, DevicePlatform::Android).await;
    assert!(f.fake.hub().simulate_external_emulator_exit(EMULATOR));
    assert_eq!(
        f.sessions_after_list().await.len(),
        2,
        "a restarting adb server hides a running emulator for a moment"
    );
    f.svc.age_absences_for_test();
    assert_eq!(f.sessions_after_list().await, [format!("t {PHONE}")]);
}

/// `adb reboot`, `adb root` or another SDK's adb: the hub lists the emulator as stopped while it still runs.
#[tokio::test]
async fn an_emulator_that_adb_still_names_keeps_its_session() {
    let f = fixture(vec![emulator()]).await;
    let now = Arc::new(Mutex::new(DevicePresence::default()));
    presence(&f.svc, &now);
    f.open("t", EMULATOR, DevicePlatform::Android).await;
    assert!(f.fake.hub().simulate_external_emulator_exit(EMULATOR));
    let set = |entries: &[&str]| {
        now.lock().unwrap().adb = entries.iter().map(|e| (*e).to_owned()).collect();
    };
    set(&["emulator-5554:Offline"]);
    for _ in 0..3 {
        assert_eq!(f.sessions_after_list().await.len(), 1);
        f.svc.age_absences_for_test();
    }
    // Hidden once, then named again: the count starts over.
    set(&["emulator-55540:Device"]);
    assert_eq!(f.sessions_after_list().await.len(), 1);
    f.svc.age_absences_for_test();
    set(&["emulator-5554:Offline"]);
    assert_eq!(f.sessions_after_list().await.len(), 1);
    set(&[]);
    assert_eq!(f.sessions_after_list().await.len(), 1);
    f.svc.age_absences_for_test();
    assert!(f.sessions_after_list().await.is_empty());
    assert!(f.bridge.released.lock().unwrap().len() == 1);
}

#[tokio::test]
async fn an_incomplete_listing_keeps_sessions() {
    let f = fixture(vec![sim(SIM), emulator()]).await;
    f.open("t", SIM, DevicePlatform::Ios).await;
    f.open("t", EMULATOR, DevicePlatform::Android).await;
    f.fake.hub().fail_simulator_list(true);
    assert!(f.fake.hub().remove_device(SIM));
    assert_eq!(f.sessions_after_list().await.len(), 2);
    // Only the platform that could not be listed is skipped.
    assert!(f.fake.hub().simulate_external_emulator_exit(EMULATOR));
    assert_eq!(f.sessions_after_list().await.len(), 2);
    f.svc.age_absences_for_test();
    assert_eq!(f.sessions_after_list().await, [format!("t {SIM}")]);
    f.fake.hub().fail_simulator_list(false);
    assert!(f.sessions_after_list().await.is_empty());
}

#[tokio::test]
async fn an_unplugged_phone_ends_only_after_two_complete_listings() {
    let f = fixture(vec![phone()]).await;
    f.open("t", PHONE, DevicePlatform::Android).await;
    let open = [format!("t {PHONE}")];
    // A loose cable: gone in one listing, back in the next.
    assert!(f.fake.hub().remove_device(PHONE));
    assert_eq!(f.sessions_after_list().await, open);
    f.fake.hub().add_device(phone());
    assert_eq!(f.sessions_after_list().await, open);
    assert!(f.fake.hub().remove_device(PHONE));
    assert_eq!(
        f.sessions_after_list().await,
        open,
        "the listings without it are counted in a row"
    );
    // Several clients refresh within the same moment: that is still one absence.
    for _ in 0..3 {
        assert_eq!(f.sessions_after_list().await, open);
    }
    f.svc.age_absences_for_test();
    assert!(f.sessions_after_list().await.is_empty());
    assert_eq!(
        *f.bridge.released.lock().unwrap(),
        [(PHONE.to_owned(), "t".to_owned())]
    );
}

fn presence(svc: &DeviceService, now: &Arc<Mutex<DevicePresence>>) {
    let now = now.clone();
    svc.set_presence_probe_for_test(Arc::new(move || {
        let now = now.lock().unwrap().clone();
        Box::pin(async move { now })
    }));
}

#[tokio::test]
async fn presence_runs_for_an_open_session_without_listeners() {
    let f = fixture(vec![phone()]).await;
    let now = Arc::new(Mutex::new(DevicePresence::default()));
    now.lock().unwrap().adb.insert(format!("{PHONE}:Device"));
    presence(&f.svc, &now);
    f.open("t", PHONE, DevicePlatform::Android).await;
    let mut last = None;
    assert!(!f.svc.presence_tick(&mut last).await, "baseline");
    assert!(f.fake.hub().remove_device(PHONE));
    now.lock().unwrap().adb.clear();
    assert!(f.svc.presence_tick(&mut last).await, "unplugged");
    assert_eq!(f.svc.sessions_for_thread("t").await.len(), 1);
    // Nothing changes any more, but the first absence is still waiting for its second listing.
    f.svc.age_absences_for_test();
    assert!(f.svc.presence_tick(&mut last).await);
    assert!(f.svc.sessions_for_thread("t").await.is_empty());
    assert!(
        !f.svc.presence_tick(&mut last).await,
        "no session and nobody listening"
    );
}

#[tokio::test]
async fn presence_notices_a_simulator_that_was_shut_down() {
    let f = fixture(vec![sim(SIM)]).await;
    let booted = Arc::new(Mutex::new(Some(std::collections::BTreeSet::from([
        SIM.to_owned()
    ]))));
    f.svc.set_simulator_probe_for_test({
        let booted = booted.clone();
        Arc::new(move || {
            let now = booted.lock().unwrap().clone();
            Box::pin(async move { now })
        })
    });
    f.open("t", SIM, DevicePlatform::Ios).await;
    let mut last = None;
    assert!(!f.svc.presence_tick(&mut last).await);
    assert!(!f.svc.presence_tick(&mut last).await, "still running");
    // A probe that could not answer proves nothing.
    *booted.lock().unwrap() = None;
    assert!(!f.svc.presence_tick(&mut last).await);
    assert!(f.fake.hub().remove_device(SIM));
    *booted.lock().unwrap() = Some(Default::default());
    assert!(f.svc.presence_tick(&mut last).await);
    assert!(f.svc.sessions_for_thread("t").await.is_empty());
}

/// The service half of a phone's "Remove from thread": one thread's session of one device, and no power-off.
#[tokio::test]
async fn closing_one_device_of_one_thread_leaves_every_other_session_and_the_device() {
    let f = fixture(vec![sim(SIM), sim(OTHER_SIM)]).await;
    f.open("t1", SIM, DevicePlatform::Ios).await;
    f.open("t1", OTHER_SIM, DevicePlatform::Ios).await;
    f.open("t2", SIM, DevicePlatform::Ios).await;
    f.svc
        .close(super::DeviceCloseInput {
            host_id: Some("local".into()),
            thread_id: "t1".into(),
            // A client may spell a simulator's UUID in lower case; it is the same device.
            device_id: Some(SIM_LOWER.into()),
            shutdown: Some(false),
        })
        .await
        .unwrap();
    assert_eq!(
        f.sessions_after_list().await,
        [format!("t1 {OTHER_SIM}"), format!("t2 {SIM}")]
    );
    assert_eq!(
        *f.bridge.released.lock().unwrap(),
        [(SIM.to_owned(), "t1".to_owned())]
    );
    assert!(f.fake.hub().log().shutdowns.is_empty());
    assert!(f.fake.hub().devices().iter().all(|d| d.booted));
}

#[tokio::test]
async fn a_session_opened_while_a_listing_ran_is_not_judged_by_it() {
    let f = fixture(vec![sim(SIM)]).await;
    let before = f.svc.local_sessions();
    f.open("t", SIM, DevicePlatform::Ios).await;
    // The older listing publishes a state in which the simulator was not running yet.
    f.svc.publish(true, |cur, _| {
        let mut next = cur.clone();
        next.devices.clear();
        next
    });
    let listed = super::service_absence::ListedCompletely {
        simulators: true,
        android: true,
        iphones: true,
    };
    f.svc.end_sessions_of_gone_devices(&before, listed).await;
    assert_eq!(f.svc.sessions_for_thread("t").await.len(), 1);
}

#[test]
fn the_running_simulators_are_read_from_simctl() {
    let json = r#"{"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-26-0":[
        {"udid":"A-1","state":"Booted"},{"udid":"A-2","state":"Shutting Down"}],"other":[]}}"#;
    let booted = super::service_absence::parse_booted_simulators(json).unwrap();
    assert_eq!(booted.into_iter().collect::<Vec<_>>(), ["A-1"]);
    assert!(super::service_absence::parse_booted_simulators("").is_none());
    assert!(super::service_absence::parse_booted_simulators("{}").is_none());
}
