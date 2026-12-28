//! A command given before a pause does not run after the resume, whatever lease is live by then.

use std::sync::Arc;

use crate::guards::PrivacyCurtainGate;
use crate::protocol::{
    ActionEffect, BatchActionRequest, CommandTarget, CommandVerdict, LiveInputEvent, PhoneCommand,
    PhoneError,
};
use crate::{Goat2PhoneAdapter, MockPhoneDriver, PauseSource};

fn adapter() -> (Arc<Goat2PhoneAdapter>, Arc<MockPhoneDriver>, String) {
    let driver = Arc::new(MockPhoneDriver::default());
    driver.set_locked(false);
    let id = driver.descriptor().device_id;
    let adapter = Arc::new(Goat2PhoneAdapter::with_mock(Arc::clone(&driver)));
    (adapter, driver, id)
}

async fn control(adapter: &Goat2PhoneAdapter, id: &str) -> u64 {
    let lease = adapter.claim_control(id, "agent").await.unwrap();
    assert_eq!(adapter.observe(id).await.verdict, CommandVerdict::Confirmed);
    lease.control_epoch
}

async fn pause_and_resume(adapter: &Goat2PhoneAdapter, id: &str) {
    adapter.pause(id).await.unwrap();
    adapter.resume(id).await.unwrap();
}

fn home() -> PhoneCommand {
    PhoneCommand::Button {
        button: "home".to_owned(),
    }
}

#[test]
fn the_epoch_only_grows_and_belongs_to_one_device() {
    let gate = Arc::new(PrivacyCurtainGate::new());
    let mut last = gate.pause_epoch("Phone-A");
    for count in [
        |g: &PrivacyCurtainGate| g.count_stop(Some("phone-a")),
        |g: &PrivacyCurtainGate| g.count_unexplained_pause("PHONE-A"),
        |g: &PrivacyCurtainGate| g.count_stop(None),
    ] {
        count(&gate);
        let now = gate.pause_epoch("Phone-A");
        assert!(now > last);
        last = now;
    }
    assert_eq!(
        gate.pause_epoch("phone-b"),
        1,
        "only the stop of everything"
    );
}

#[tokio::test]
async fn a_command_that_waited_through_a_pause_and_a_resume_is_refused() {
    let (adapter, driver, id) = adapter();
    control(&adapter, &id).await;
    // Another command holds the device.
    let lock = adapter.device_recovery_lock(&id);
    let busy = lock.lock().await;
    // Names no control epoch, so the lease that is live when it runs would do.
    let waiting = {
        let (adapter, id) = (Arc::clone(&adapter), id.clone());
        tokio::spawn(async move { adapter.act(CommandTarget::new(id), home()).await })
    };
    while Arc::strong_count(&lock) < 3 {
        tokio::task::yield_now().await;
    }
    pause_and_resume(&adapter, &id).await;
    control(&adapter, &id).await;
    let before = driver.command_count();
    drop(busy);

    let receipt = waiting.await.unwrap();
    assert_eq!(receipt.verdict, CommandVerdict::Refused);
    assert_eq!(receipt.effect, ActionEffect::NotSent);
    assert_eq!(receipt.error_code.as_deref(), Some("stale_control_epoch"));
    assert_eq!(receipt.detail["code"], "stale_pause_epoch");
    assert!(
        receipt.detail["currentPauseEpoch"].as_u64() > receipt.detail["givenPauseEpoch"].as_u64()
    );
    assert_eq!(driver.command_count(), before, "nothing reached the phone");
    // A new command runs.
    let receipt = adapter.act(CommandTarget::new(id), home()).await;
    assert_eq!(receipt.verdict, CommandVerdict::Confirmed, "{receipt:?}");
}

#[tokio::test]
async fn the_rest_of_a_batch_stays_behind_a_pause_that_was_lifted() {
    let (adapter, driver, id) = adapter();
    control(&adapter, &id).await;
    let target = CommandTarget::new(id.as_str()).fenced(&adapter.privacy_curtain());
    let batch = |steps| BatchActionRequest {
        steps,
        stop_on_failure: true,
    };
    let engine = adapter.command_engine();
    let first = engine
        .execute_batch(target.clone(), batch(vec![home()]))
        .await;
    assert_eq!(first.final_verdict, CommandVerdict::Confirmed);
    pause_and_resume(&adapter, &id).await;
    control(&adapter, &id).await;
    let before = driver.command_count();
    let rest = engine
        .execute_batch(target, batch(vec![home(), home()]))
        .await;
    assert_eq!((rest.completed_steps, rest.halted), (0, true));
    assert_eq!(rest.receipts[0].detail["code"], "stale_pause_epoch");
    assert_eq!(driver.command_count(), before);
}

#[tokio::test]
async fn a_stop_and_a_pause_nobody_explains_count_as_well() {
    let (adapter, _driver, id) = adapter();
    let given = || CommandTarget::new(id.as_str()).fenced(&adapter.privacy_curtain());

    let target = given();
    adapter.emergency_stop_device(&id).await;
    adapter.resume(&id).await.unwrap();
    assert!(matches!(
        target.check_pause(),
        Err(PhoneError::StalePauseEpoch { .. })
    ));

    let target = given();
    adapter.emergency_stop_all().await;
    adapter.resume_all().await.unwrap();
    assert!(target.check_pause().is_err());

    let target = given();
    adapter.latch_sidecar_paused_with_source(&id, PauseSource::Unknown);
    let found = given();
    adapter.latch_sidecar_paused_with_source(&id, PauseSource::Unknown);
    assert!(target.check_pause().is_err());
    assert!(
        found.check_pause().is_ok(),
        "seeing the same pause again is no new one"
    );
}

#[tokio::test]
async fn live_input_that_waited_is_refused_and_a_finger_still_goes_up() {
    let (adapter, _driver, id) = adapter();
    control(&adapter, &id).await;
    let lock = adapter.device_recovery_lock(&id);
    let busy = lock.lock().await;
    let epoch_later = {
        let state = adapter.lock_state(&id).await.unwrap();
        // The pause, the resume and the new claim each raise it by one.
        state.control_epoch + 3
    };
    let send = |event| {
        let (adapter, id) = (Arc::clone(&adapter), id.clone());
        tokio::spawn(async move { adapter.send_live_input(&id, epoch_later, event).await })
    };
    let begin = send(LiveInputEvent::Text {
        text: "hello".to_owned(),
    });
    let cancel = send(LiveInputEvent::TouchCancel { contact_id: 1 });
    while Arc::strong_count(&lock) < 4 {
        tokio::task::yield_now().await;
    }
    pause_and_resume(&adapter, &id).await;
    assert_eq!(control(&adapter, &id).await, epoch_later);
    drop(busy);
    assert!(matches!(
        begin.await.unwrap(),
        Err(PhoneError::StalePauseEpoch { .. })
    ));
    assert_eq!(cancel.await.unwrap(), Ok(ActionEffect::Done));
}

/// The pause lifts a held finger. When that fails, the lease of the touch is over and its own TouchCancel is refused.
#[tokio::test]
async fn a_finger_that_a_pause_could_not_lift_blocks_input_and_can_still_be_released() {
    for resumed in [false, true] {
        let (adapter, driver, id) = adapter();
        let held = control(&adapter, &id).await;
        let begin = LiveInputEvent::TouchBegin {
            contact_id: 1,
            x: 0.5,
            y: 0.5,
            edge: crate::DigitizerEdge::None,
        };
        assert_eq!(
            adapter.send_live_input(&id, held, begin).await,
            Ok(ActionEffect::Done)
        );
        driver.arm_release_hid_transport_fault();
        adapter.pause(&id).await.unwrap();
        if resumed {
            adapter.resume(&id).await.unwrap();
            let lease = adapter.claim_control(&id, "agent").await.unwrap();
            let text = LiveInputEvent::Text {
                text: "hello".to_owned(),
            };
            assert!(matches!(
                adapter
                    .send_live_input(&id, lease.control_epoch, text)
                    .await,
                Err(PhoneError::TaintedSession { .. })
            ));
        }
        let cancel = LiveInputEvent::TouchCancel { contact_id: 1 };
        assert!(adapter.send_live_input(&id, held, cancel).await.is_err());
        let before = driver.release_hid_count();
        let target = CommandTarget::with_epoch(&id, held);
        let receipt = adapter.act(target, PhoneCommand::ReleaseHid).await;
        assert_eq!(
            receipt.verdict,
            CommandVerdict::Confirmed,
            "resumed: {resumed}"
        );
        assert_eq!(driver.release_hid_count(), before + 1);
    }
}

fn hello() -> LiveInputEvent {
    LiveInputEvent::Text {
        text: "hello".to_owned(),
    }
}

/// A release that was refused before it was sent left the finger down. The next input lifts it first.
#[tokio::test]
async fn a_release_that_was_refused_is_made_up_for_before_the_next_input() {
    let (adapter, driver, id) = adapter();
    control(&adapter, &id).await;
    driver.arm_release_hid_busy();
    adapter.pause(&id).await.unwrap();
    assert_eq!(driver.release_hid_count(), 1);
    adapter.resume(&id).await.unwrap();
    let lease = adapter.claim_control(&id, "agent").await.unwrap();

    driver.arm_release_hid_busy();
    assert!(matches!(
        adapter
            .send_live_input(&id, lease.control_epoch, hello())
            .await,
        Err(PhoneError::TaintedSession { .. })
    ));
    assert_eq!(driver.release_hid_count(), 2);
    let sent = adapter
        .send_live_input(&id, lease.control_epoch, hello())
        .await;
    assert_eq!(sent, Ok(ActionEffect::Done));
    assert_eq!(driver.release_hid_count(), 3);
    let again = adapter
        .send_live_input(&id, lease.control_epoch, hello())
        .await;
    assert_eq!(again, Ok(ActionEffect::Done));
    assert_eq!(driver.release_hid_count(), 3, "nothing is owed any more");
}

#[tokio::test]
async fn input_waits_for_the_release_of_a_pause_that_is_still_running() {
    let (adapter, driver, id) = adapter();
    control(&adapter, &id).await;
    let permits = Arc::new(tokio::sync::Semaphore::new(0));
    driver.hold_release_hid(Arc::clone(&permits));
    let pause = {
        let (adapter, id) = (Arc::clone(&adapter), id.clone());
        tokio::spawn(async move { adapter.pause(&id).await })
    };
    let released = async {
        while driver.release_hid_count() == 0 {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), released)
        .await
        .expect("the pause lifts the finger");
    adapter.resume(&id).await.unwrap();
    let epoch = adapter
        .claim_control(&id, "agent")
        .await
        .unwrap()
        .control_epoch;
    let input = {
        let (adapter, id) = (Arc::clone(&adapter), id.clone());
        tokio::spawn(async move { adapter.send_live_input(&id, epoch, hello()).await })
    };
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    assert!(!input.is_finished(), "the finger is not up yet");
    permits.add_permits(1);
    pause.await.unwrap().unwrap();
    assert_eq!(input.await.unwrap(), Ok(ActionEffect::Done));
    assert_eq!(driver.release_hid_count(), 1);
}

async fn released(driver: &MockPhoneDriver, count: u64) {
    let reached = async {
        while driver.release_hid_count() < count {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), reached)
        .await
        .expect("a release did not start");
}

/// A stop while a pause still lifts the finger. Its own release waits, outlives the short wait of the stop, and input after the
/// resume comes last.
#[tokio::test]
async fn an_emergency_stop_never_releases_next_to_a_pause() {
    for everything in [false, true] {
        let (adapter, driver, id) = adapter();
        control(&adapter, &id).await;
        let permits = Arc::new(tokio::sync::Semaphore::new(0));
        driver.hold_release_hid(Arc::clone(&permits));
        let pause = {
            let (adapter, id) = (Arc::clone(&adapter), id.clone());
            tokio::spawn(async move { adapter.pause(&id).await })
        };
        released(&driver, 1).await;
        let engine = adapter.command_engine();
        let report = if everything {
            engine.emergency_stop_all_report().await
        } else {
            engine.emergency_stop_device_report(&id).await
        };
        assert_eq!(report.errors.len(), 1, "the stop does not wait for long");
        assert_eq!(
            driver.release_hid_count(),
            1,
            "everything: {everything}, two releases at once"
        );

        adapter.resume(&id).await.unwrap();
        let epoch = adapter
            .claim_control(&id, "agent")
            .await
            .unwrap()
            .control_epoch;
        let input = {
            let (adapter, id) = (Arc::clone(&adapter), id.clone());
            tokio::spawn(async move { adapter.send_live_input(&id, epoch, hello()).await })
        };
        permits.add_permits(1);
        released(&driver, 2).await;
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
        assert!(!input.is_finished(), "the release of the stop still runs");
        permits.add_permits(1);
        assert_eq!(input.await.unwrap(), Ok(ActionEffect::Done));
        pause.await.unwrap().unwrap();
        assert_eq!(driver.release_hid_count(), 2, "none comes after the input");
    }
}

/// A pause holds the turn, a stop queues behind it, and a third release behind both. The release of the stop must not open the way
/// for input while the third one is still to come.
#[tokio::test]
async fn input_never_overtakes_a_release_that_queued_behind_a_stop() {
    for give_back in [true, false] {
        let (adapter, driver, id) = adapter();
        control(&adapter, &id).await;
        let permits = Arc::new(tokio::sync::Semaphore::new(0));
        driver.hold_release_hid(Arc::clone(&permits));
        let settle = || async {
            for _ in 0..500 {
                tokio::task::yield_now().await;
            }
        };
        let pause = {
            let (adapter, id) = (Arc::clone(&adapter), id.clone());
            tokio::spawn(async move { adapter.pause(&id).await })
        };
        released(&driver, 1).await;
        adapter
            .command_engine()
            .emergency_stop_device_report(&id)
            .await;
        let queued = {
            let (adapter, id) = (Arc::clone(&adapter), id.clone());
            tokio::spawn(async move {
                if give_back {
                    adapter.release_control(&id, None, None).await.unwrap();
                } else {
                    let target = CommandTarget::new(id.as_str());
                    let engine = adapter.command_engine();
                    let receipt = engine.execute_one(target, PhoneCommand::ReleaseHid).await;
                    assert_eq!(receipt.verdict, CommandVerdict::Confirmed);
                }
            })
        };
        settle().await;
        assert_eq!(driver.release_hid_count(), 1, "one at a time");
        adapter.resume(&id).await.unwrap();
        let epoch = adapter
            .claim_control(&id, "agent")
            .await
            .unwrap()
            .control_epoch;

        // The pause and the stop get their releases. A third that starts now is still running below.
        permits.add_permits(2);
        released(&driver, 2).await;
        settle().await;
        let input = {
            let (adapter, id) = (Arc::clone(&adapter), id.clone());
            tokio::spawn(async move { adapter.send_live_input(&id, epoch, hello()).await })
        };
        settle().await;
        let started = driver.release_hid_count();
        assert!(
            !input.is_finished() || started == 2,
            "give_back: {give_back}, the input overtook a release"
        );
        permits.add_permits(10);
        assert_eq!(input.await.unwrap(), Ok(ActionEffect::Done));
        pause.await.unwrap().unwrap();
        queued.await.unwrap();
        settle().await;
        assert_eq!(
            driver.release_hid_count(),
            started,
            "none starts after the input"
        );
    }
}

/// Giving control back lifts the finger too. A phone that never answers that one cannot keep a stop from trying.
#[tokio::test(start_paused = true)]
async fn a_hung_release_of_control_does_not_hold_up_a_later_stop_for_good() {
    let (adapter, driver, id) = adapter();
    control(&adapter, &id).await;
    let permits = Arc::new(tokio::sync::Semaphore::new(0));
    driver.hold_release_hid(Arc::clone(&permits));
    let given_back = {
        let (adapter, id) = (Arc::clone(&adapter), id.clone());
        tokio::spawn(async move { adapter.release_control(&id, None, None).await })
    };
    released(&driver, 1).await;
    adapter
        .command_engine()
        .emergency_stop_device_report(&id)
        .await;
    assert_eq!(driver.release_hid_count(), 1, "one at a time");
    tokio::time::advance(std::time::Duration::from_secs(6)).await;
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    assert_eq!(driver.release_hid_count(), 2, "the stop gets its turn");
    given_back.await.unwrap().unwrap();
}

/// The stop gave up waiting, but its release is already on the way to the phone.
#[tokio::test]
async fn a_release_that_a_stop_no_longer_waits_for_still_keeps_input_back() {
    let (adapter, driver, id) = adapter();
    control(&adapter, &id).await;
    let permits = Arc::new(tokio::sync::Semaphore::new(0));
    driver.hold_release_hid(Arc::clone(&permits));
    let report = adapter
        .command_engine()
        .emergency_stop_device_report(&id)
        .await;
    assert_eq!(report.errors.len(), 1);
    adapter.resume(&id).await.unwrap();
    let epoch = adapter
        .claim_control(&id, "agent")
        .await
        .unwrap()
        .control_epoch;
    let input = {
        let (adapter, id) = (Arc::clone(&adapter), id.clone());
        tokio::spawn(async move { adapter.send_live_input(&id, epoch, hello()).await })
    };
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    assert!(!input.is_finished());
    assert_eq!(driver.release_hid_count(), 1, "nobody sends a second one");
    permits.add_permits(1);
    assert_eq!(input.await.unwrap(), Ok(ActionEffect::Done));
    assert_eq!(driver.release_hid_count(), 1);
}

/// The first pause still lifts the finger when the phone is resumed and paused again.
#[tokio::test]
async fn an_older_release_does_not_count_for_a_newer_pause() {
    let (adapter, driver, id) = adapter();
    control(&adapter, &id).await;
    let permits = Arc::new(tokio::sync::Semaphore::new(0));
    driver.hold_release_hid(Arc::clone(&permits));
    let pause = || {
        let (adapter, id) = (Arc::clone(&adapter), id.clone());
        tokio::spawn(async move { adapter.pause(&id).await })
    };
    let first = pause();
    released(&driver, 1).await;
    adapter.resume(&id).await.unwrap();
    let before = adapter.pause_source(&id);
    let second = pause();
    let paused = async {
        while !adapter.command_engine().is_device_paused(&id) {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), paused)
        .await
        .expect("the second pause");
    assert_eq!(before, None);
    permits.add_permits(1);
    released(&driver, 2).await;
    assert!(!second.is_finished(), "its own release still runs");
    permits.add_permits(1);
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    assert_eq!(driver.release_hid_count(), 2);
}

#[cfg(unix)]
mod sidecar {
    use serde_json::{Value, json};

    use super::*;
    use crate::test_sidecar::{DEVICE, Fake, frame, observed, refused_with, status};

    fn phone() -> Fake {
        Fake::new(|method, _| match method {
            "status" | "describe" => status(false),
            "observe" => observed(frame(json!({}))),
            "act" | "batch" | "tap_point" => json!({ "ok": true, "result": Value::Null }),
            _ => json!({ "ok": true, "result": { "paused": false, "controlEpoch": 1 } }),
        })
    }

    #[tokio::test]
    async fn every_call_that_acts_is_checked_right_before_it_is_sent() {
        let fake = phone();
        let sidecar = fake.adapter.sidecar_transport();
        let target = CommandTarget::with_epoch(DEVICE, 1).fenced(&fake.adapter.privacy_curtain());
        fake.adapter.privacy_curtain().count_stop(Some(DEVICE));
        let stale = |err| assert!(matches!(err, PhoneError::StalePauseEpoch { .. }), "{err:?}");
        let steps = vec![PhoneCommand::Observe, home()];
        let batch = BatchActionRequest {
            steps,
            stop_on_failure: true,
        };
        stale(sidecar.act(&target, &home()).await.unwrap_err());
        stale(sidecar.batch(&target, &batch).await.unwrap_err());
        let fill = sidecar.commit_fill_secret(&target, "token", "hunter2", Default::default());
        stale(fill.await.unwrap_err());
        for method in ["act", "batch", "commit_fill_secret"] {
            assert_eq!(fake.count(method), 0, "{method}");
        }
        // Looking and letting go are not inputs.
        let _ = sidecar.act(&target, &PhoneCommand::ReleaseHid).await;
        assert_eq!(fake.count("act"), 1);
        let _ = sidecar.observe(&target).await.unwrap();
    }

    #[tokio::test]
    async fn a_press_that_waited_through_a_pause_never_reaches_the_sidecar() {
        let fake = Arc::new(phone());
        fake.observe().await;
        let lock = fake.adapter.device_recovery_lock(DEVICE);
        let busy = lock.lock().await;
        let press = {
            let fake = Arc::clone(&fake);
            tokio::spawn(async move { fake.press("home").await })
        };
        while Arc::strong_count(&lock) < 3 {
            tokio::task::yield_now().await;
        }
        let gate = fake.adapter.privacy_curtain();
        gate.count_stop(Some(DEVICE));
        drop(busy);
        let receipt = press.await.unwrap();
        refused_with(
            &receipt,
            "stale_control_epoch",
            "a press from before the pause",
        );
        assert_eq!(receipt.detail["code"], "stale_pause_epoch");
        assert_eq!(fake.count("act"), 0);
    }
}
