use super::test_fake::FakeAdb;
use super::*;

const USB: &str = "R5CT1234ABC";
const WIFI: &str = "192.168.1.20:41234";

#[tokio::test]
async fn first_viewer_saves_and_applies_and_last_release_restores_exact_value() {
    let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "2")]);
    let ka = AndroidKeepAwake::new(adb.clone());
    assert!(ka.acquire(USB).await);
    assert_eq!(
        adb.value(USB, "stay_on_while_plugged_in").as_deref(),
        Some("7")
    );
    assert!(
        adb.calls()
            .iter()
            .any(|(_, c)| c == "input keyevent KEYCODE_WAKEUP")
    );
    let after_first = adb.calls().len();
    assert!(ka.acquire(USB).await, "second viewer shares the hold");
    assert_eq!(
        adb.calls().len(),
        after_first,
        "refcounted: no second save/apply"
    );
    ka.release(USB).await;
    assert_eq!(
        adb.value(USB, "stay_on_while_plugged_in").as_deref(),
        Some("7")
    );
    ka.release(USB).await;
    assert_eq!(
        adb.value(USB, "stay_on_while_plugged_in").as_deref(),
        Some("2")
    );
    assert_eq!(ka.holders(USB).await, 0);
    assert!(
        !adb.calls()
            .iter()
            .any(|(_, c)| c.contains("screen_off_timeout")),
        "USB devices keep their screen-off timeout"
    );
}

#[tokio::test]
async fn unset_original_is_deleted_on_restore() {
    let adb = FakeAdb::with(&[]);
    let ka = AndroidKeepAwake::new(adb.clone());
    assert!(ka.acquire(USB).await);
    assert_eq!(
        adb.value(USB, "stay_on_while_plugged_in").as_deref(),
        Some("7")
    );
    ka.release(USB).await;
    assert_eq!(adb.value(USB, "stay_on_while_plugged_in"), None);
    assert!(
        adb.calls()
            .iter()
            .any(|(_, c)| c == "settings delete global stay_on_while_plugged_in")
    );
}

#[tokio::test]
async fn wireless_adb_also_saves_and_restores_screen_off_timeout() {
    let adb = FakeAdb::with(&[
        (WIFI, "stay_on_while_plugged_in", "0"),
        (WIFI, "screen_off_timeout", "30000"),
    ]);
    let ka = AndroidKeepAwake::new(adb.clone());
    assert!(ka.acquire(WIFI).await);
    assert_eq!(
        adb.value(WIFI, "screen_off_timeout").as_deref(),
        Some(WIRELESS_SCREEN_OFF_TIMEOUT_MS)
    );
    ka.release(WIFI).await;
    assert_eq!(
        adb.value(WIFI, "stay_on_while_plugged_in").as_deref(),
        Some("0")
    );
    assert_eq!(
        adb.value(WIFI, "screen_off_timeout").as_deref(),
        Some("30000")
    );
}

#[tokio::test]
async fn forced_restore_and_shutdown_restore_ignore_remaining_holders() {
    let adb = FakeAdb::with(&[
        (USB, "stay_on_while_plugged_in", "1"),
        (WIFI, "stay_on_while_plugged_in", "3"),
    ]);
    let ka = AndroidKeepAwake::new(adb.clone());
    ka.acquire(USB).await;
    ka.acquire(USB).await;
    ka.acquire(WIFI).await;
    ka.restore_now(WIFI).await;
    assert_eq!(
        adb.value(WIFI, "stay_on_while_plugged_in").as_deref(),
        Some("3")
    );
    ka.restore_all().await;
    assert_eq!(
        adb.value(USB, "stay_on_while_plugged_in").as_deref(),
        Some("1")
    );
    assert_eq!(ka.holders(USB).await, 0);
    let before = adb.calls().len();
    ka.release(USB).await;
    assert_eq!(
        adb.calls().len(),
        before,
        "release after shutdown restore is a no-op"
    );
}

#[tokio::test]
async fn unrestorable_original_or_unreachable_device_is_never_mutated() {
    let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "7; reboot")]);
    let ka = AndroidKeepAwake::new(adb.clone());
    assert!(!ka.acquire(USB).await);
    assert!(
        !adb.calls()
            .iter()
            .any(|(_, c)| c.starts_with("settings put"))
    );
    ka.release(USB).await;
    assert_eq!(adb.calls().len(), 1, "only the read happened");

    let disabled = AndroidKeepAwake::new(Arc::new(DisabledAdbShell));
    assert!(!disabled.acquire(USB).await);
    disabled.release(USB).await;
}

/// Review P1: a new viewer must never observe GOAT's temporary value as the original while a
/// restore is still in flight; acquire and restore are serialized per serial.
#[tokio::test]
async fn acquire_waits_for_an_in_flight_restore_and_saves_the_real_original() {
    let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "2")]);
    let ka = Arc::new(AndroidKeepAwake::new(adb.clone()));
    assert!(ka.acquire(USB).await);
    let (entered, release) = adb.gate("settings put global stay_on_while_plugged_in 2");
    let releasing = {
        let ka = ka.clone();
        tokio::spawn(async move { ka.release(USB).await })
    };
    entered.notified().await;
    let acquiring = {
        let ka = ka.clone();
        tokio::spawn(async move { ka.acquire(USB).await })
    };
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        adb.count("settings get global stay_on_while_plugged_in"),
        1,
        "the new acquire waited for the restore instead of reading GOAT's 7"
    );
    release.notify_one();
    releasing.await.unwrap();
    assert!(acquiring.await.unwrap());
    assert_eq!(
        adb.value(USB, "stay_on_while_plugged_in").as_deref(),
        Some("7")
    );
    ka.release(USB).await;
    assert_eq!(
        adb.value(USB, "stay_on_while_plugged_in").as_deref(),
        Some("2")
    );
}

/// Review P1: a failed restore keeps the original values pending; the next viewer reuses
/// them (never re-reading GOAT's 7) and a later release or retry puts them back.
#[tokio::test]
async fn failed_restore_keeps_originals_pending_until_a_later_restore_succeeds() {
    let adb = FakeAdb::with(&[
        (WIFI, "stay_on_while_plugged_in", "2"),
        (WIFI, "screen_off_timeout", "30000"),
    ]);
    let ka = AndroidKeepAwake::new(adb.clone());
    assert!(ka.acquire(WIFI).await);
    adb.fail("settings put system screen_off_timeout 30000");
    ka.release(WIFI).await;
    assert_eq!(
        adb.value(WIFI, "stay_on_while_plugged_in").as_deref(),
        Some("2")
    );
    assert_eq!(
        adb.value(WIFI, "screen_off_timeout").as_deref(),
        Some(WIRELESS_SCREEN_OFF_TIMEOUT_MS)
    );
    assert!(ka.is_pending(WIFI));

    let reads = adb.count("settings get system screen_off_timeout");
    assert!(ka.acquire(WIFI).await);
    assert_eq!(
        adb.count("settings get system screen_off_timeout"),
        reads,
        "the pending original is reused, not re-read from the mutated device"
    );
    adb.fail("settings put system screen_off_timeout 30000");
    ka.release(WIFI).await;
    assert!(ka.is_pending(WIFI));
    adb.heal();
    ka.retry_pending().await;
    assert_eq!(
        adb.value(WIFI, "screen_off_timeout").as_deref(),
        Some("30000")
    );
    assert_eq!(
        adb.value(WIFI, "stay_on_while_plugged_in").as_deref(),
        Some("2")
    );
    assert!(!ka.is_pending(WIFI));
    assert!(!ka.has_pending());
}

/// Review P1: a host that dies (or times out on shutdown) mid-hold leaves a persisted record
/// that the next host restores.
#[tokio::test]
async fn persisted_record_survives_a_restart_and_is_restored() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("device").join("android-keep-awake.json");
    let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "1")]);
    {
        let crashed = AndroidKeepAwake::with_store(adb.clone(), Some(store.clone()));
        assert!(crashed.acquire(USB).await);
        assert_eq!(
            adb.value(USB, "stay_on_while_plugged_in").as_deref(),
            Some("7")
        );
    }
    assert!(store.exists());
    let next = AndroidKeepAwake::with_store(adb.clone(), Some(store.clone()));
    assert!(next.has_pending());
    next.retry_pending().await;
    assert_eq!(
        adb.value(USB, "stay_on_while_plugged_in").as_deref(),
        Some("1")
    );
    assert!(
        !store.exists(),
        "nothing pending: the record file is removed"
    );
    assert!(!AndroidKeepAwake::with_store(adb.clone(), Some(store)).has_pending());
}

/// A restore cancelled mid-flight (shutdown timeout) keeps its record for the retry.
#[tokio::test]
async fn cancelled_restore_stays_pending() {
    let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "3")]);
    let ka = Arc::new(AndroidKeepAwake::new(adb.clone()));
    ka.acquire(USB).await;
    let (entered, _release) = adb.gate("settings put global stay_on_while_plugged_in 3");
    let restoring = {
        let ka = ka.clone();
        tokio::spawn(async move { ka.restore_all().await })
    };
    entered.notified().await;
    restoring.abort();
    let _ = restoring.await;
    assert!(ka.is_pending(USB));
    ka.retry_pending().await;
    assert_eq!(
        adb.value(USB, "stay_on_while_plugged_in").as_deref(),
        Some("3")
    );
    assert!(!ka.is_pending(USB));
}

/// Review round 2 P1: if the restore record cannot be committed, the phone is not changed.
#[tokio::test]
async fn unwritable_store_refuses_to_change_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("device");
    std::fs::write(&blocker, b"not a directory").unwrap();
    let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "2")]);
    let ka =
        AndroidKeepAwake::with_store(adb.clone(), Some(blocker.join("android-keep-awake.json")));
    assert!(!ka.acquire(USB).await);
    assert_eq!(
        adb.value(USB, "stay_on_while_plugged_in").as_deref(),
        Some("2")
    );
    assert!(
        !adb.calls()
            .iter()
            .any(|(_, c)| c.starts_with("settings put"))
    );
    assert!(!ka.is_pending(USB));
}

/// Review round 2 P1: records of different serials are committed one at a time, so the file
/// always ends up holding every pending record (checked by reloading it).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_serials_all_land_in_the_persisted_records() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("device").join("android-keep-awake.json");
    let serials: Vec<String> = (0..24).map(|i| format!("SERIAL{i:02}")).collect();
    let table: Vec<(String, String, String)> = serials
        .iter()
        .map(|s| {
            (
                s.clone(),
                "stay_on_while_plugged_in".to_owned(),
                "1".to_owned(),
            )
        })
        .collect();
    let refs: Vec<(&str, &str, &str)> = table
        .iter()
        .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str()))
        .collect();
    let adb = FakeAdb::with(&refs);
    let ka = Arc::new(AndroidKeepAwake::with_store(
        adb.clone(),
        Some(store.clone()),
    ));
    let concurrent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let max_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    ka.set_store_probe_for_test({
        let concurrent = concurrent.clone();
        let max_seen = max_seen.clone();
        Arc::new(move || {
            let now = concurrent.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            max_seen.fetch_max(now, std::sync::atomic::Ordering::SeqCst);
            // discipline-allow: test-fixed-sleep deliberate 1ms hold inside store-commit probe to expose concurrent lock violations; moved verbatim from android_keep_awake.rs
            std::thread::sleep(Duration::from_millis(1));
            concurrent.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        })
    });
    let tasks: Vec<_> = serials
        .iter()
        .cloned()
        .map(|serial| {
            let ka = ka.clone();
            tokio::spawn(async move { ka.acquire(&serial).await })
        })
        .collect();
    for task in tasks {
        assert!(task.await.unwrap());
    }
    assert_eq!(
        max_seen.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "one commit at a time"
    );
    let reloaded = AndroidKeepAwake::with_store(adb.clone(), Some(store.clone()));
    for serial in &serials {
        assert!(reloaded.is_pending(serial), "{serial} lost from the store");
    }
}

/// DEV-KA-LOOP: a gone/offline ephemeral Android emulator record is pruned cleanly instead
/// of retrying every 6s forever, while a disconnected physical Android device record stays
/// pending until the phone reconnects.
#[tokio::test]
async fn gone_emulator_record_is_pruned_while_physical_device_retries() {
    const EMU: &str = "emulator-5554";
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("device").join("android-keep-awake.json");
    let adb = FakeAdb::with(&[
        (EMU, "stay_on_while_plugged_in", "1"),
        (USB, "stay_on_while_plugged_in", "2"),
    ]);
    let ka = AndroidKeepAwake::with_store(adb.clone(), Some(store.clone()));
    assert!(ka.acquire(EMU).await);
    assert!(ka.acquire(USB).await);

    // Both devices disappear before release.
    adb.fail_serial(EMU, "adb: device 'emulator-5554' not found");
    adb.fail_serial(USB, "adb: device 'R5CT1234ABC' not found");
    ka.release(EMU).await;
    ka.release(USB).await;

    assert!(
        !ka.is_pending(EMU),
        "gone ephemeral emulator record must be pruned immediately"
    );
    assert!(
        ka.is_pending(USB),
        "disconnected physical Android device must remain pending for retry"
    );

    // A second retry_pending() must not issue any more adb calls for emulator-5554.
    let emu_calls_before = adb.calls().iter().filter(|(s, _)| s == EMU).count();
    ka.retry_pending().await;
    let emu_calls_after = adb.calls().iter().filter(|(s, _)| s == EMU).count();
    assert_eq!(
        emu_calls_after, emu_calls_before,
        "pruned emulator must not be retried again"
    );
    assert!(ka.is_pending(USB));

    // Persisted store reflects only the physical device; once it reconnects, restore succeeds.
    let reloaded = AndroidKeepAwake::with_store(adb.clone(), Some(store.clone()));
    assert!(!reloaded.is_pending(EMU));
    assert!(reloaded.is_pending(USB));
    adb.heal_serial(USB);
    reloaded.retry_pending().await;
    assert_eq!(
        adb.value(USB, "stay_on_while_plugged_in").as_deref(),
        Some("2")
    );
    assert!(!reloaded.has_pending());
    assert!(!store.exists());
}
