//! Emulators and simulators end a pause that no person made. Physical phones never do (#7070).

use super::*;

impl Phone {
    async fn recover(&self, device: &str, may_start: bool) -> bool {
        self.adapter
            .recover_transition_pause(device, may_start, &|| false)
            .await
    }

    /// The sidecar holds a pause this host knows nothing about. After a restart it still refuses
    /// input for it, although its lock no longer says so.
    async fn paused_by_nobody_known(device: &str, restarted: bool) -> Self {
        let phone = Self::new();
        phone.state.lock().unwrap().with_phone = true;
        phone.adapter.discover_devices().await;
        phone.claim(device).await.unwrap();
        {
            let mut state = phone.state.lock().unwrap();
            state.stored.insert(device.to_owned());
            state.paused.insert(device.to_owned());
        }
        if restarted {
            phone.stop_daemon();
            phone.claim(device).await.unwrap();
            for _ in 0..2 {
                assert_eq!(phone.press(device).await.verdict, CommandVerdict::Refused);
            }
        } else {
            phone
                .claim(device)
                .await
                .expect_err("the sidecar says paused");
        }
        assert!(phone.adapter.is_device_stopped(device));
        phone
    }

    #[track_caller]
    fn assert_kept(&self, device: &str, source: PauseSource, case: &str) {
        assert_eq!(self.adapter.pause_source(device), Some(source), "{case}");
        assert!(self.adapter.is_device_stopped(device), "{case}");
    }
}

/// A frozen, restarted or reconnected emulator or simulator is not left paused by nobody (#7070).
#[tokio::test]
async fn a_virtual_device_recovers_from_a_pause_no_person_made() {
    for device in [EMULATOR, OTHER] {
        for restarted in [false, true] {
            let phone = Phone::paused_by_nobody_known(device, restarted).await;
            phone.assert_kept(device, PauseSource::SidecarTransition, device);
            assert!(phone.recover(device, true).await);
            phone.assert_not_paused(device);
            phone.claim(device).await.unwrap();
            Phone::assert_input_went(&phone.press(device).await);
        }
    }
}

/// The same pause on a physical phone stays until a person resumes it.
#[tokio::test]
async fn a_physical_phone_never_recovers_by_itself() {
    for restarted in [false, true] {
        let phone = Phone::paused_by_nobody_known(PHYSICAL, restarted).await;
        phone.assert_kept(PHYSICAL, PauseSource::Unknown, "unknown");
        assert!(!phone.recover(PHYSICAL, true).await);
        phone.assert_kept(PHYSICAL, PauseSource::Unknown, "unknown");
        assert!(phone.state.lock().unwrap().stored.contains(PHYSICAL));

        phone.adapter.resume(PHYSICAL).await.unwrap();
        phone.claim(PHYSICAL).await.unwrap();
        Phone::assert_input_went(&phone.press(PHYSICAL).await);
    }
    let phone = Phone::new();
    phone.state.lock().unwrap().with_phone = true;
    phone.claim(PHYSICAL).await.unwrap();
    phone.adapter.pause(PHYSICAL).await.unwrap();
    assert!(!phone.recover(PHYSICAL, true).await);
    phone.assert_kept(PHYSICAL, PauseSource::Operator, "operator");
}

/// What a person did stays, also after the device or the sidecar started again.
#[tokio::test]
async fn a_virtual_device_keeps_what_a_person_paused() {
    for device in [EMULATOR, OTHER] {
        for source in [
            PauseSource::Operator,
            PauseSource::HumanTakeover,
            PauseSource::EmergencyStop,
        ] {
            let phone = Phone::paused_by_nobody_known(device, false).await;
            match source {
                PauseSource::Operator => {
                    phone.adapter.pause(device).await.unwrap();
                }
                PauseSource::EmergencyStop => {
                    phone.adapter.emergency_stop_device(device).await;
                }
                _ => phone
                    .adapter
                    .latch_sidecar_paused_with_source(device, source),
            }
            for restarted in [false, true] {
                if restarted {
                    phone.stop_daemon();
                }
                let recovered = phone.recover(device, true).await;
                assert!(!recovered, "{device} {source:?}");
                phone.assert_kept(device, source, device);
            }
            let input = phone.press(device).await;
            assert_eq!(input.verdict, CommandVerdict::Refused, "{input:?}");
        }
        let phone = Phone::paused_by_nobody_known(device, false).await;
        phone.adapter.emergency_stop_all().await;
        assert!(!phone.recover(device, true).await);
        assert!(phone.adapter.is_emergency_stopped());
        assert!(phone.state.lock().unwrap().stored_global);
    }
}

/// A secure screen, a raised curtain and a screen that cannot be read keep the pause.
#[tokio::test]
async fn a_virtual_device_stays_paused_behind_a_secure_screen_or_a_curtain() {
    for device in [EMULATOR, OTHER] {
        let phone = Phone::paused_by_nobody_known(device, false).await;
        phone.state.lock().unwrap().secure_screen = true;
        assert!(!phone.recover(device, true).await);
        phone.assert_kept(device, PauseSource::SidecarTransition, "secure screen");
        phone.state.lock().unwrap().secure_screen = false;

        let curtain = phone.adapter.privacy_curtain().acquire_device_hold(device);
        assert!(!phone.recover(device, true).await);
        phone.assert_kept(device, PauseSource::SidecarTransition, "curtain");
        drop(curtain);

        phone.state.lock().unwrap().unplugged = Some(device.to_owned());
        assert!(!phone.recover(device, true).await);
        phone.assert_kept(device, PauseSource::SidecarTransition, "not listed");
        phone.state.lock().unwrap().unplugged = None;

        assert!(phone.recover(device, true).await);
    }
}

/// Following the device list never starts the sidecar. Opening the device does.
#[tokio::test]
async fn a_recovery_starts_the_sidecar_only_when_it_may() {
    let phone = Phone::paused_by_nobody_known(EMULATOR, false).await;
    phone.stop_daemon();
    assert!(!phone.recover(EMULATOR, false).await);
    assert!(!phone.state.lock().unwrap().running);
    assert!(phone.recover(EMULATOR, true).await);
    phone.assert_not_paused(EMULATOR);
}

/// An iPhone is known by its exact id in one place and in lowercase in another. Resuming everything
/// clears its curtain in either case.
#[tokio::test]
async fn resuming_everything_clears_a_curtain_in_any_letter_case() {
    let (phone, panel) = Phone::with_panel();
    panel.pause(OTHER).await.unwrap();
    panel.privacy_curtain().set_device_curtain(OTHER, true);
    phone.stop_daemon();
    phone.adapter.resume_all().await.unwrap();
    phone.assert_not_paused(OTHER);
}

/// Opening a device and the device list can recover it at once, and a person can press Resume in
/// between. Nobody is left with a paused sidecar.
#[tokio::test]
async fn recoveries_at_once_never_pause_the_device_again() {
    let phone = Phone::paused_by_nobody_known(EMULATOR, false).await;
    let (first, second) = tokio::join!(
        phone.recover(EMULATOR, true),
        phone.recover(EMULATOR, false)
    );
    assert!(first && second);
    assert!(phone.state.lock().unwrap().stored.is_empty());

    let phone = Phone::paused_by_nobody_known(EMULATOR, false).await;
    let adapter = Arc::clone(&phone.adapter);
    phone.state.lock().unwrap().after_resume = Some(Hook(Box::new(move || {
        adapter.forget_device_pause(EMULATOR);
    })));
    assert!(phone.recover(EMULATOR, true).await);
    phone.assert_not_paused(EMULATOR);
    phone.claim(EMULATOR).await.unwrap();
    Phone::assert_input_went(&phone.press(EMULATOR).await);
}

/// A person who pauses the device while it is being recovered wins.
#[tokio::test]
async fn a_pause_during_a_recovery_stays() {
    for device in [EMULATOR, OTHER] {
        let phone = Phone::paused_by_nobody_known(device, false).await;
        let adapter = Arc::clone(&phone.adapter);
        phone.state.lock().unwrap().after_resume = Some(Hook(Box::new(move || {
            adapter.record_operator_pause(device);
        })));
        assert!(!phone.recover(device, true).await);
        phone.assert_kept(device, PauseSource::Operator, device);
        assert!(phone.state.lock().unwrap().stored.contains(device));
    }
}

/// Closing a session follows the same rules as opening the device.
#[tokio::test]
async fn closing_a_session_keeps_a_pause_that_opening_would_keep() {
    for device in [EMULATOR, OTHER] {
        let phone = Phone::paused_by_nobody_known(device, false).await;
        let close = |active: bool| {
            let adapter = Arc::clone(&phone.adapter);
            async move { adapter.clear_ephemeral_pause(device, &|| active).await }
        };
        phone.state.lock().unwrap().secure_screen = true;
        assert!(!close(false).await);
        phone.state.lock().unwrap().secure_screen = false;
        assert!(!close(true).await);
        let curtain = phone.adapter.privacy_curtain().acquire_device_hold(device);
        assert!(!close(false).await);
        drop(curtain);
        phone.assert_kept(device, PauseSource::SidecarTransition, device);
        assert!(phone.state.lock().unwrap().stored.contains(device));

        // Gone already: the next open ends it.
        phone.state.lock().unwrap().unplugged = Some(device.to_owned());
        assert!(!close(false).await);
        phone.state.lock().unwrap().unplugged = None;
        assert!(phone.recover(device, true).await);

        phone.state.lock().unwrap().paused.insert(device.to_owned());
        assert!(close(false).await);
        phone.assert_not_paused(device);
        assert!(phone.state.lock().unwrap().paused.is_empty());
    }
}

/// An emergency stop that lands at the very end of a resume of everything, while a newer pause of
/// one device is sent again, is not cleared.
#[tokio::test]
async fn an_emergency_stop_at_the_end_of_resume_all_wins() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.adapter.emergency_stop_all().await;
    let pausing = Arc::clone(&phone.adapter);
    let stopping = Arc::clone(&phone.adapter);
    {
        let mut state = phone.state.lock().unwrap();
        state.after_lift = Some(Hook(Box::new(move || {
            pausing.record_operator_pause(EMULATOR);
        })));
        state.after_pause = Some(Hook(Box::new(move || {
            stopping.privacy_curtain().set_global_curtain(true);
            stopping.count_global_stop();
        })));
    }
    phone.adapter.resume_all().await.unwrap_err();
    assert!(phone.adapter.is_emergency_stopped());
    assert!(phone.state.lock().unwrap().stored_global);
}
