//! Regression tests for VULN-2 P1-2: in-process phone foreground & security TOCTOU enforcement.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use crate::{
    ActionEffect, BoundingBox, ClipboardAction, ClipboardCapabilityScope, CommandEngine,
    CommandTarget, CommandVerdict, DeviceCapabilities, DeviceDescriptor, DigitizerEdge,
    DriverCommand, ElementRef, FillSecretMode, Goat2PhoneAdapter, Goat2PhoneConfig, LiveInputEvent,
    LockStateReport, MockPhoneDriver, Observation, ObservedElement, Orientation, PhoneCommand,
    PhoneDriver, PhoneError, Platform, PrivacyCurtainGate, ScrollDirection,
    ScrollUntilVisibleOptions, SecretAccessScope, SecretAliasMeta, SecretHandle, SecretProvider,
    SecretValue, SnapshotId, SwipeMotion,
};

#[tokio::test]
async fn inproc_mutating_commands_reject_protected_app_switch_after_observe() {
    let driver = Arc::new(MockPhoneDriver::new("mock-toctou-1"));
    driver.set_locked(false);
    driver.set_foreground_bundle(Some("com.example.shop".to_owned()));
    let adapter = Goat2PhoneAdapter::with_mock(Arc::clone(&driver));
    adapter.guard_toggles().set_block_sensitive_apps(true);

    let lease = adapter
        .claim_control("mock-toctou-1", "tester")
        .await
        .expect("claim control");
    let target = CommandTarget::with_epoch("mock-toctou-1", lease.control_epoch);

    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    let snap = obs.snapshot_id.expect("observe snapshot id");

    // Foreground switches to a protected app after observe() with no new observe() call.
    driver.set_foreground_bundle(Some("com.apple.Passwords".to_owned()));

    let commands = [
        PhoneCommand::PressKey {
            key: "Return".to_owned(),
        },
        PhoneCommand::Button {
            button: "home".to_owned(),
        },
        PhoneCommand::Tap {
            ref_id: "@e1".to_owned(),
            snapshot_id: Some(snap.clone()),
        },
        PhoneCommand::Fill {
            ref_id: "@e1".to_owned(),
            text: "hello".to_owned(),
            snapshot_id: Some(snap),
        },
        PhoneCommand::Swipe {
            start_x: 100,
            start_y: 500,
            end_x: 100,
            end_y: 200,
            duration_ms: 200,
            motion: SwipeMotion::Flick,
            edge: DigitizerEdge::None,
        },
        PhoneCommand::Pinch {
            center_x: 150.0,
            center_y: 300.0,
            scale: 1.5,
            span_pt: Some(80.0),
            duration_ms: 200,
        },
        PhoneCommand::Rotate {
            center_x: 150.0,
            center_y: 300.0,
            angle_radians: 0.5,
            radius_pt: Some(80.0),
            duration_ms: 200,
        },
        PhoneCommand::ScrollUntilVisible {
            options: ScrollUntilVisibleOptions {
                direction: ScrollDirection::Down,
                target_text: Some("Checkout".to_owned()),
                ..ScrollUntilVisibleOptions::default()
            },
        },
        PhoneCommand::OpenApp {
            bundle_id: "com.example.other".to_owned(),
        },
    ];

    for cmd in commands {
        let method = cmd.method_name();
        let receipt = adapter.act(target.clone(), cmd).await;
        assert_eq!(
            receipt.verdict,
            CommandVerdict::Refused,
            "{method} must refuse when live foreground switched to protected app"
        );
        assert_eq!(
            receipt.error_code.as_deref(),
            Some("hard_denied_app"),
            "{method} must return hard_denied_app, got {receipt:?}"
        );
        assert!(receipt.nothing_sent, "{method} must not send input");
    }
    assert!(driver.tapped_refs().is_empty());

    // Live input (TouchBegin, TouchMove, TouchEnd, Text) must also refuse fail-closed on protected
    // foreground switch.
    for ev in [
        LiveInputEvent::TouchBegin {
            contact_id: 0,
            x: 100.0,
            y: 200.0,
            edge: DigitizerEdge::None,
        },
        LiveInputEvent::TouchMove {
            contact_id: 0,
            x: 110.0,
            y: 210.0,
        },
        LiveInputEvent::TouchEnd {
            contact_id: 0,
            x: 110.0,
            y: 210.0,
        },
        LiveInputEvent::Text {
            text: "secret".to_owned(),
        },
    ] {
        let err = adapter
            .send_live_input("mock-toctou-1", lease.control_epoch, ev.clone())
            .await
            .expect_err("live input must refuse on protected foreground switch");
        assert!(
            matches!(err, PhoneError::PolicyDenied { ref code, .. } if code == "hard_denied_app"),
            "expected hard_denied_app for {ev:?}, got {err:?}"
        );
    }
    assert!(driver.live_input_events().is_empty());
}

#[tokio::test]
async fn inproc_press_key_and_button_reject_benign_fg_change_and_secure_screen() {
    let driver = Arc::new(MockPhoneDriver::new("mock-toctou-2"));
    driver.set_locked(false);
    driver.set_foreground_bundle(Some("com.example.shop".to_owned()));
    let adapter = Goat2PhoneAdapter::with_mock(Arc::clone(&driver));
    adapter.guard_toggles().set_block_sensitive_apps(true);

    let lease = adapter
        .claim_control("mock-toctou-2", "tester")
        .await
        .expect("claim control");
    let target = CommandTarget::with_epoch("mock-toctou-2", lease.control_epoch);

    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    // Benign app switch A -> B after observe() fails closed with foreground_changed.
    driver.set_foreground_bundle(Some("com.example.notes".to_owned()));
    for cmd in [
        PhoneCommand::PressKey {
            key: "Return".to_owned(),
        },
        PhoneCommand::Button {
            button: "home".to_owned(),
        },
    ] {
        let receipt = adapter.act(target.clone(), cmd).await;
        assert_eq!(receipt.verdict, CommandVerdict::Refused);
        assert_eq!(receipt.error_code.as_deref(), Some("foreground_changed"));
        assert!(receipt.nothing_sent);
    }

    // Same app, but secure screen flips on after observe() -> fails closed.
    driver.set_foreground_bundle(Some("com.example.shop".to_owned()));
    driver.set_secure_screen_detected(true);
    let secure_res = adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(secure_res.verdict, CommandVerdict::Refused);
    assert_eq!(
        secure_res.error_code.as_deref(),
        Some("secure_screen_detected")
    );
    assert!(secure_res.nothing_sent);

    // Live secure field appearing with has_password_field == false must also block PressKey.
    driver.set_secure_screen_detected(false);
    let snap_placeholder = SnapshotId::new("placeholder").unwrap();
    driver.set_custom_elements(Some(vec![ObservedElement {
        element_ref: ElementRef::new(snap_placeholder, "@e9").unwrap(),
        role: "secure_text_field".to_owned(),
        label: "Passcode".to_owned(),
        value: None,
        bounds: BoundingBox {
            x: 40.0,
            y: 200.0,
            width: 200.0,
            height: 44.0,
        },
        enabled: true,
        is_secure: true,
    }]));
    let sec_key = adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(sec_key.verdict, CommandVerdict::Refused);
    assert_eq!(sec_key.error_code.as_deref(), Some("policy_denied"));
    assert!(sec_key.nothing_sent);

    // Clear secure field -> PressKey succeeds on matching benign app.
    driver.set_custom_elements(None);
    let ok = adapter
        .act(
            target,
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(ok.verdict, CommandVerdict::Confirmed);
}

#[tokio::test]
async fn inproc_final_toctou_recheck_blocks_dispatch_when_curtain_raises_during_probe() {
    struct RaceProbeDriver {
        curtain: Arc<PrivacyCurtainGate>,
        arm_curtain_on_probe: AtomicBool,
        sent_commands: AtomicUsize,
        sent_live_inputs: AtomicUsize,
        clipboard_writes: AtomicUsize,
    }

    #[async_trait]
    impl PhoneDriver for RaceProbeDriver {
        fn platform(&self) -> Platform {
            Platform::Mock
        }
        fn capabilities(&self) -> DeviceCapabilities {
            DeviceCapabilities {
                platform: Platform::Mock,
                supports_ax_tree: true,
                supports_hevc_stream: false,
                supports_hid_input: true,
                supports_lock_state: true,
                supports_zero_touch_secret: false,
                implemented: true,
            }
        }
        async fn list_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError> {
            Ok(vec![])
        }
        async fn lock_state(&self, _device_id: &str) -> Result<LockStateReport, PhoneError> {
            Ok(LockStateReport::Unlocked)
        }
        async fn observe(&self, device_id: &str) -> Result<Observation, PhoneError> {
            if self.arm_curtain_on_probe.swap(false, Ordering::SeqCst) {
                self.curtain.set_device_curtain(device_id, true);
            }
            let snap = SnapshotId::new("snap-race-1").unwrap();
            Ok(Observation {
                device_id: device_id.to_owned(),
                snapshot_id: snap.clone(),
                platform: Platform::Mock,
                orientation: Orientation::Portrait,
                foreground_bundle: Some("com.example.shop".to_owned()),
                locked: Some(false),
                secure_screen_detected: false,
                has_password_field: false,
                masked_regions: Vec::new(),
                viewport_width: Some(390.0),
                viewport_height: Some(844.0),
                keyboard_summary: None,
                elements: vec![ObservedElement {
                    element_ref: ElementRef::new(snap, "@e1").unwrap(),
                    role: "button".to_owned(),
                    label: "Go".to_owned(),
                    value: None,
                    bounds: BoundingBox {
                        x: 10.0,
                        y: 10.0,
                        width: 80.0,
                        height: 40.0,
                    },
                    enabled: true,
                    is_secure: false,
                }],
            })
        }
        async fn send_command(
            &self,
            _device_id: &str,
            _command: DriverCommand,
            _control_epoch: u64,
        ) -> Result<ActionEffect, PhoneError> {
            self.sent_commands.fetch_add(1, Ordering::SeqCst);
            Ok(ActionEffect::Done)
        }
        async fn release_hid(&self, _device_id: &str) -> Result<(), PhoneError> {
            Ok(())
        }
        async fn send_live_input(
            &self,
            _device_id: &str,
            _event: LiveInputEvent,
            _control_epoch: u64,
        ) -> Result<ActionEffect, PhoneError> {
            self.sent_live_inputs.fetch_add(1, Ordering::SeqCst);
            Ok(ActionEffect::Done)
        }
        async fn write_clipboard(
            &self,
            _device_id: &str,
            _text: &str,
            _control_epoch: u64,
        ) -> Result<ActionEffect, PhoneError> {
            self.clipboard_writes.fetch_add(1, Ordering::SeqCst);
            Ok(ActionEffect::Done)
        }
    }

    let curtain = Arc::new(PrivacyCurtainGate::new());
    let driver = Arc::new(RaceProbeDriver {
        curtain: Arc::clone(&curtain),
        arm_curtain_on_probe: AtomicBool::new(false),
        sent_commands: AtomicUsize::new(0),
        sent_live_inputs: AtomicUsize::new(0),
        clipboard_writes: AtomicUsize::new(0),
    });
    let engine = CommandEngine::new()
        .with_privacy_curtain(Arc::clone(&curtain))
        .with_clipboard_scope(ClipboardCapabilityScope::ReadWrite);
    engine
        .register_device_driver(
            DeviceDescriptor {
                device_id: "race-dev-1".to_owned(),
                host_id: "local".to_owned(),
                platform: Platform::Mock,
                name: "Race Mock".to_owned(),
                os_version: "18.0".to_owned(),
                transport: "mock_inproc".to_owned(),
                locked: Some(false),
                orientation: Orientation::Portrait,
                scale_factor: 3.0,
                scale_factor_estimated: false,
            },
            Arc::clone(&driver) as Arc<dyn PhoneDriver>,
        )
        .await;
    let lease = engine.claim_control("race-dev-1", "tester").await.unwrap();
    let target = CommandTarget::with_epoch("race-dev-1", lease.control_epoch);

    assert_eq!(
        engine
            .execute_one(target.clone(), PhoneCommand::Observe)
            .await
            .verdict,
        CommandVerdict::Confirmed
    );

    // Curtain flips on during the pre-dispatch live probe -> PressKey must refuse with 0 dispatches.
    driver.arm_curtain_on_probe.store(true, Ordering::SeqCst);
    let res = engine
        .execute_one(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(res.verdict, CommandVerdict::Refused);
    assert_eq!(res.error_code.as_deref(), Some("privacy_curtain_active"));
    assert_eq!(driver.sent_commands.load(Ordering::SeqCst), 0);
    curtain.set_device_curtain("race-dev-1", false);

    // Same race on dispatch_live_input -> must refuse with 0 live input dispatches.
    driver.arm_curtain_on_probe.store(true, Ordering::SeqCst);
    let live_res = engine
        .dispatch_live_input(
            "race-dev-1",
            lease.control_epoch,
            LiveInputEvent::TouchBegin {
                contact_id: 0,
                x: 20.0,
                y: 20.0,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert!(matches!(live_res, Err(PhoneError::ControlLocked(_))));
    assert_eq!(driver.sent_live_inputs.load(Ordering::SeqCst), 0);
    curtain.set_device_curtain("race-dev-1", false);

    // Same race on Clipboard::Write -> must refuse with 0 clipboard writes.
    driver.arm_curtain_on_probe.store(true, Ordering::SeqCst);
    let clip_res = engine
        .execute_one(
            target,
            PhoneCommand::Clipboard {
                action: ClipboardAction::Write,
                text: Some("hi".to_owned()),
                scope: Some(ClipboardCapabilityScope::ReadWrite),
            },
        )
        .await;
    assert_eq!(clip_res.verdict, CommandVerdict::Refused);
    assert_eq!(
        clip_res.error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    assert_eq!(driver.clipboard_writes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn inproc_fill_secret_rejects_pre_and_post_resolve_foreground_switch() {
    struct SwitchingSecretProvider {
        driver: Arc<MockPhoneDriver>,
        switch_to: Mutex<Option<String>>,
        resolve_calls: AtomicUsize,
    }

    #[async_trait]
    impl SecretProvider for SwitchingSecretProvider {
        fn provider_id(&self) -> &'static str {
            "switching_host_provider"
        }
        fn requires_unlocked_device(&self) -> bool {
            true
        }
        async fn list_aliases(&self) -> Result<Vec<SecretAliasMeta>, PhoneError> {
            Ok(vec![])
        }
        async fn resolve(
            &self,
            _handle: &SecretHandle,
            _scope: &SecretAccessScope,
        ) -> Result<SecretValue, PhoneError> {
            self.resolve_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(bundle) = self.switch_to.lock().unwrap().take() {
                self.driver.set_foreground_bundle(Some(bundle));
            }
            Ok(SecretValue::new("s3cr3t-value-1".to_owned()))
        }
    }

    let driver = Arc::new(MockPhoneDriver::new("mock-fill-toctou"));
    driver.set_locked(false);
    driver.set_foreground_bundle(Some("com.example.login".to_owned()));
    let snap_placeholder = SnapshotId::new("placeholder").unwrap();
    driver.set_custom_elements(Some(vec![ObservedElement {
        element_ref: ElementRef::new(snap_placeholder, "@e1").unwrap(),
        role: "secure_text_field".to_owned(),
        label: "Password".to_owned(),
        value: None,
        bounds: BoundingBox {
            x: 40.0,
            y: 200.0,
            width: 280.0,
            height: 44.0,
        },
        enabled: true,
        is_secure: true,
    }]));

    let provider = Arc::new(SwitchingSecretProvider {
        driver: Arc::clone(&driver),
        switch_to: Mutex::new(None),
        resolve_calls: AtomicUsize::new(0),
    });
    let cfg = Goat2PhoneConfig {
        secret_provider: Some(Arc::clone(&provider) as Arc<dyn SecretProvider>),
        ..Goat2PhoneConfig::default()
    };
    let adapter = Goat2PhoneAdapter::new(cfg);
    adapter.guard_toggles().set_block_sensitive_apps(true);
    adapter
        .register_device_driver(
            driver.descriptor(),
            Arc::clone(&driver) as Arc<dyn PhoneDriver>,
        )
        .await;
    let lease = adapter
        .claim_control("mock-fill-toctou", "tester")
        .await
        .unwrap();
    let target = CommandTarget::with_epoch("mock-fill-toctou", lease.control_epoch);

    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    let snap = obs.snapshot_id.unwrap();

    // 1. Pre-resolve switch to protected app must refuse BEFORE provider.resolve() is called.
    driver.set_foreground_bundle(Some("com.apple.Passwords".to_owned()));
    let pre = adapter
        .act(
            target.clone(),
            PhoneCommand::FillSecret {
                handle: SecretHandle::new("secret_alias_1").unwrap(),
                mode: FillSecretMode::Text,
                snapshot_id: Some(snap.clone()),
                ref_id: Some("@e1".to_owned()),
            },
        )
        .await;
    assert_eq!(pre.verdict, CommandVerdict::Refused);
    assert_eq!(pre.error_code.as_deref(), Some("hard_denied_app"));
    assert_eq!(
        provider.resolve_calls.load(Ordering::SeqCst),
        0,
        "one-use host secret must not be resolved when live pre-check fails"
    );
    assert!(driver.filled_secret_sha256s().is_empty());

    // 2. Post-resolve switch during provider.resolve().await must refuse before fill_secret_at().
    driver.set_foreground_bundle(Some("com.example.login".to_owned()));
    *provider.switch_to.lock().unwrap() = Some("com.apple.Passwords".to_owned());
    let post = adapter
        .act(
            target.clone(),
            PhoneCommand::FillSecret {
                handle: SecretHandle::new("secret_alias_1").unwrap(),
                mode: FillSecretMode::Text,
                snapshot_id: Some(snap.clone()),
                ref_id: Some("@e1".to_owned()),
            },
        )
        .await;
    assert_eq!(post.verdict, CommandVerdict::Refused);
    assert_eq!(post.error_code.as_deref(), Some("hard_denied_app"));
    assert_eq!(provider.resolve_calls.load(Ordering::SeqCst), 1);
    assert!(
        driver.filled_secret_sha256s().is_empty(),
        "post-resolve protected app switch must block fill_secret_at"
    );

    // 3. Stable benign unlocked app succeeds (verifies no self-curtain false positive).
    driver.set_foreground_bundle(Some("com.example.login".to_owned()));
    let ok = adapter
        .act(
            target,
            PhoneCommand::FillSecret {
                handle: SecretHandle::new("secret_alias_1").unwrap(),
                mode: FillSecretMode::Text,
                snapshot_id: Some(snap),
                ref_id: Some("@e1".to_owned()),
            },
        )
        .await;
    assert_eq!(ok.verdict, CommandVerdict::Confirmed, "got {ok:?}");
    assert_eq!(driver.filled_secret_sha256s().len(), 1);
}
