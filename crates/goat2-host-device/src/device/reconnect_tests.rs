//! `device.open` while a physical Android phone re-enumerates on USB. The pause between two looks at adb is replaced,
//! so nothing here sleeps, and each pause is where the phone's state changes.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
use super::{
    DeviceError, DeviceOpenInput, DevicePlatform, DeviceService, DeviceSession,
    LOCAL_DEVICE_HOST_ID,
};

const PHONE: &str = "R3CT00FAKE";

fn phone() -> FakeHubDevice {
    FakeHubDevice::android(PHONE, "SM-F936N")
        .booted()
        .physical()
}

fn adb_line(state: &str, transport_id: u32) -> String {
    format!("{PHONE} {state} usb:1-1 model:SM_F936N transport_id:{transport_id}\n")
}

struct Fixture {
    svc: Arc<DeviceService>,
    fake: Arc<FakeDeviceHost>,
    pauses: Arc<Mutex<Vec<Duration>>>,
    _tmp: tempfile::TempDir,
}

impl Fixture {
    async fn new(devices: Vec<FakeHubDevice>) -> Self {
        let fake = FakeDeviceHost::with_android(devices);
        let tmp = tempfile::tempdir().unwrap();
        let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake.clone());
        enable_device_support(&svc, true).await;
        let fixture = Self {
            svc,
            fake,
            pauses: Arc::default(),
            _tmp: tmp,
        };
        fixture.on_pause(|_, _, _| {});
        fixture
    }

    /// Runs `change` with the number of the pause (from 1) instead of sleeping.
    fn on_pause(
        &self,
        change: impl Fn(usize, &FakeDeviceHost, &DeviceService) + Send + Sync + 'static,
    ) {
        let (fake, svc) = (self.fake.clone(), Arc::downgrade(&self.svc));
        let pauses = self.pauses.clone();
        self.svc.set_reconnect_pause_for_test(Arc::new(move |step| {
            let count = {
                let mut pauses = pauses.lock().unwrap();
                pauses.push(step);
                pauses.len()
            };
            if let Some(svc) = svc.upgrade() {
                change(count, &fake, &svc);
            }
            Box::pin(std::future::ready(()))
        }));
    }

    fn pauses(&self) -> usize {
        self.pauses.lock().unwrap().len()
    }

    async fn open(&self, id: &str) -> Result<DeviceSession, DeviceError> {
        self.svc
            .open(DeviceOpenInput {
                thread_id: "t-usb".into(),
                host_id: None,
                device_id: id.into(),
                platform: DevicePlatform::Android,
                boot: Some(true),
            })
            .await
    }
}

/// The report from the Galaxy Z Fold 4: listed, then gone from adb, then `offline`, then back as a new transport.
#[tokio::test]
async fn open_succeeds_when_the_phone_comes_back_on_the_third_look() {
    let f = Fixture::new(vec![phone()]).await;
    assert!(f.fake.hub().remove_device(PHONE));
    f.on_pause(|count, fake, _| match count {
        1 => fake.android().set_adb_output(&adb_line("offline", 694)),
        _ => {
            fake.hub().add_device(phone());
            fake.android().set_adb_output(&adb_line("device", 695));
        }
    });
    let session = f.open(PHONE).await.expect("the phone came back");
    assert_eq!(session.device_id, PHONE);
    assert_eq!(f.pauses(), 2);
    let state = f.svc.state().await;
    assert!(state.devices.iter().any(|d| d.id == PHONE && d.physical));
    assert_eq!(state.sessions.len(), 1);
}

#[tokio::test]
async fn an_id_nobody_knows_is_refused_without_a_pause() {
    let f = Fixture::new(vec![phone()]).await;
    for id in ["NOPE1", "emulator-5580", "no-such-avd"] {
        let err = f.open(id).await.unwrap_err();
        assert_eq!(err.code, "device_not_found", "{id}");
    }
    assert_eq!(f.pauses(), 0);
}

#[tokio::test]
async fn an_unplugged_phone_is_refused_after_a_bounded_wait() {
    let f = Fixture::new(vec![phone()]).await;
    assert!(f.fake.hub().remove_device(PHONE));
    let err = f.open(PHONE).await.unwrap_err();
    assert_eq!(err.code, "device_not_found");
    let waited: Duration = f.pauses.lock().unwrap().iter().sum();
    assert_eq!(waited, Duration::from_millis(2_800));

    // Once it has been gone for a while there is nothing left to wait for.
    f.svc.age_left_phones_for_test();
    let before = f.pauses();
    assert_eq!(f.open(PHONE).await.unwrap_err().code, "device_not_found");
    assert_eq!(f.pauses(), before);
}

#[tokio::test]
async fn an_unauthorized_phone_says_what_the_person_has_to_do() {
    let f = Fixture::new(Vec::new()).await;
    f.fake
        .android()
        .set_adb_output(&adb_line("unauthorized", 701));
    let err = f.open(PHONE).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_str()),
        ("device_operation_failed", "device_unauthorized")
    );
    assert!(err.message.contains("Allow USB debugging"), "{err}");
    assert!(err.message.contains(PHONE), "{err}");
    assert!(err.retryable);
    assert_eq!(f.pauses(), 0, "a phone GOAT never saw is not waited for");
}

/// adb can say `unauthorized` for a moment before a phone it already trusts is back.
#[tokio::test]
async fn a_known_phone_may_be_unauthorized_for_a_moment() {
    let f = Fixture::new(vec![phone()]).await;
    assert!(f.fake.hub().remove_device(PHONE));
    f.fake
        .android()
        .set_adb_output(&adb_line("unauthorized", 694));
    f.on_pause(|count, fake, _| {
        if count == 2 {
            fake.hub().add_device(phone());
            fake.android().set_adb_output(&adb_line("device", 695));
        }
    });
    f.open(PHONE).await.expect("the phone was trusted again");
    assert_eq!(f.pauses(), 2);

    assert!(f.fake.hub().remove_device(PHONE));
    f.fake
        .android()
        .set_adb_output(&adb_line("unauthorized", 696));
    let err = f.open(PHONE).await.unwrap_err();
    assert_eq!(err.reason, "device_unauthorized");
}

/// A phone GOAT never listed is still waited for while adb is connecting it.
#[tokio::test]
async fn a_phone_adb_is_still_connecting_is_waited_for() {
    for state in ["offline", "authorizing", "connecting"] {
        let f = Fixture::new(Vec::new()).await;
        f.fake.android().set_adb_output(&adb_line(state, 1));
        f.on_pause(|_, fake, _| {
            fake.hub().add_device(phone());
            fake.android().set_adb_output(&adb_line("device", 2));
        });
        f.open(PHONE)
            .await
            .unwrap_or_else(|err| panic!("{state}: {err}"));
        assert_eq!(f.pauses(), 1, "{state}");
    }
}

/// adb has the phone back before the hub lists it.
#[tokio::test]
async fn a_listing_that_lags_behind_adb_is_read_again() {
    let f = Fixture::new(vec![phone()]).await;
    assert!(f.fake.hub().remove_device(PHONE));
    f.fake.android().set_adb_output(&adb_line("device", 695));
    f.on_pause(|_, fake, _| fake.hub().add_device(phone()));
    f.open(PHONE).await.expect("the hub caught up");
    assert_eq!(f.pauses(), 1);
}

/// An open session is a reason to wait however long the phone has been gone from the listing.
#[tokio::test]
async fn a_phone_a_thread_has_open_is_expected() {
    let f = Fixture::new(vec![phone()]).await;
    f.open(PHONE).await.unwrap();
    assert!(f.fake.hub().remove_device(PHONE));
    f.svc.list(false, None).await.unwrap();
    f.svc.age_left_phones_for_test();
    assert!(f.svc.expects_android_phone(PHONE));
    assert!(f.svc.expects_android_phone(&PHONE.to_ascii_lowercase()));
    assert!(!f.svc.expects_android_phone("NOPE1"));
}

#[tokio::test]
async fn turning_device_support_off_ends_the_wait() {
    let f = Fixture::new(vec![phone()]).await;
    assert!(f.fake.hub().remove_device(PHONE));
    f.on_pause(|_, _, svc| {
        svc.inner.lock().unwrap().config.enable_device_support = false;
    });
    assert!(f.open(PHONE).await.is_err());
    assert_eq!(f.pauses(), 1);
    assert!(
        !f.svc
            .await_android_phone(LOCAL_DEVICE_HOST_ID, PHONE)
            .await
            .unwrap()
    );
    assert_eq!(f.pauses(), 1);
}

/// A listing that fails while adb is unreadable does not hide that the phone is gone in the end.
#[tokio::test]
async fn a_failed_listing_is_forgotten_once_adb_answers() {
    let f = Fixture::new(vec![phone()]).await;
    assert!(f.fake.hub().remove_device(PHONE));
    f.svc.list(false, None).await.unwrap();
    f.fake.android().fail_adb();
    f.fake.crash_hub().await;
    f.fake.fail_hub_starts(true);
    f.on_pause(|_, fake, _| fake.android().set_adb_output(""));
    let back = f.svc.await_android_phone(LOCAL_DEVICE_HOST_ID, PHONE).await;
    assert!(!back.expect("adb answered that the phone is gone"));

    // While adb stays unreadable, the caller learns why nothing could be listed.
    f.fake.android().fail_adb();
    f.on_pause(|_, _, _| {});
    let back = f.svc.await_android_phone(LOCAL_DEVICE_HOST_ID, PHONE).await;
    assert_eq!(back.unwrap_err().code, "device_host_unavailable");
}
