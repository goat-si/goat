use crate::{
    ActionEffect, BatchActionRequest, CommandTarget, CommandVerdict, DigitizerEdge,
    Goat2PhoneAdapter, LiveInputEvent, PhoneCommand, PhoneError, SwipeMotion, SwipeRequest,
};

#[tokio::test]
async fn adapter_control_lock_observe_act_and_batch_flow() {
    let (adapter, _driver) = Goat2PhoneAdapter::with_mock_default();
    let devices = adapter.list_devices().await;
    assert_eq!(devices.len(), 1);
    let device_id = devices[0].device_id.clone();

    // Summary reports capabilities without leaking secrets.
    let summary = adapter.describe_summary(Some(&device_id)).await;
    assert_eq!(summary["devices"].as_array().unwrap().len(), 1);
    assert!(summary["driverCapabilities"].as_array().unwrap().len() >= 3);

    // Mutating command before claiming control is refused fail-closed.
    let denied = adapter
        .act(
            CommandTarget::new(&device_id),
            PhoneCommand::Button {
                button: "home".to_owned(),
            },
        )
        .await;
    assert_eq!(denied.verdict, CommandVerdict::Refused);
    assert_eq!(denied.effect, ActionEffect::NotSent);
    assert!(denied.nothing_sent);

    // Claim control, observe, and run a batch.
    let lease = adapter
        .claim_control(&device_id, "test-operator")
        .await
        .expect("claim control succeeds");
    assert!(lease.control_epoch >= 1);

    let obs = adapter
        .observe(CommandTarget::with_epoch(&device_id, lease.control_epoch))
        .await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    let snap = obs.snapshot_id.expect("observe returns snapshot id");

    let batch = adapter
        .act_batch(
            CommandTarget::with_epoch(&device_id, lease.control_epoch),
            BatchActionRequest::new(vec![
                PhoneCommand::Tap {
                    ref_id: "@e1".to_owned(),
                    snapshot_id: Some(snap),
                },
                PhoneCommand::Button {
                    button: "home".to_owned(),
                },
            ]),
        )
        .await;
    assert_eq!(batch.final_verdict, CommandVerdict::Confirmed);
    assert_eq!(batch.completed_steps, 2);
    assert!(!batch.halted);
}

#[tokio::test]
async fn adapter_live_input_enforces_epoch_privacy_curtain_and_emergency_stop() {
    let (adapter, _driver) = Goat2PhoneAdapter::with_mock_default();
    let device_id = adapter.default_device_id().await.unwrap();
    let lease = adapter
        .claim_control(&device_id, "live-viewer")
        .await
        .unwrap();

    // Live 60Hz touchBegin -> touchMove -> touchEnd succeeds at active epoch.
    for event in [
        LiveInputEvent::TouchBegin {
            contact_id: 0,
            x: 120.0,
            y: 400.0,
            edge: DigitizerEdge::Bottom,
        },
        LiveInputEvent::TouchMove {
            contact_id: 0,
            x: 120.0,
            y: 300.0,
        },
        LiveInputEvent::TouchEnd {
            contact_id: 0,
            x: 120.0,
            y: 200.0,
        },
    ] {
        let effect = adapter
            .send_live_input(&device_id, lease.control_epoch, event)
            .await
            .expect("live input succeeds");
        assert_eq!(effect, ActionEffect::Done);
    }

    // Stale epoch is refused fail-closed.
    let stale = adapter
        .send_live_input(
            &device_id,
            lease.control_epoch + 99,
            LiveInputEvent::TouchMove {
                contact_id: 0,
                x: 120.0,
                y: 250.0,
            },
        )
        .await;
    assert!(matches!(stale, Err(PhoneError::StaleControlEpoch { .. })));

    // Privacy curtain blocks live input immediately.
    let _hold = adapter.privacy_curtain().acquire_device_hold(&device_id);
    let curtained = adapter
        .send_live_input(
            &device_id,
            lease.control_epoch,
            LiveInputEvent::TouchBegin {
                contact_id: 0,
                x: 10.0,
                y: 10.0,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert!(matches!(curtained, Err(PhoneError::ControlLocked(_))));
    drop(_hold);

    // Emergency stop fences all devices and activates global privacy curtain.
    let report = adapter.emergency_stop_all().await;
    assert_eq!(report.stopped_devices, 1);
    assert!(report.privacy_curtain_active);
    let after_estop = adapter
        .send_live_input(
            &device_id,
            lease.control_epoch,
            LiveInputEvent::TouchCancel { contact_id: 0 },
        )
        .await;
    assert!(matches!(after_estop, Err(PhoneError::ControlLocked(_))));
}

#[tokio::test]
async fn adapter_swipe_with_options_validates_finite_coordinates() {
    let (adapter, _driver) = Goat2PhoneAdapter::with_mock_default();
    let device_id = adapter.default_device_id().await.unwrap();
    let lease = adapter.claim_control(&device_id, "op").await.unwrap();

    let bad = adapter
        .swipe_with_options(
            CommandTarget::with_epoch(&device_id, lease.control_epoch),
            SwipeRequest {
                start_x: f64::NAN,
                start_y: 10.0,
                end_x: 10.0,
                end_y: 200.0,
                duration_ms: 250,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Top,
            },
        )
        .await;
    assert_eq!(bad.verdict, CommandVerdict::Refused);
    assert!(bad.nothing_sent);

    let ok = adapter
        .swipe_with_options(
            CommandTarget::with_epoch(&device_id, lease.control_epoch),
            SwipeRequest {
                start_x: 180.0,
                start_y: 600.0,
                end_x: 180.0,
                end_y: 200.0,
                duration_ms: 180,
                motion: SwipeMotion::Flick,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert_eq!(ok.verdict, CommandVerdict::Confirmed);
}

#[tokio::test]
async fn swipe_with_options_enforces_policy_guard_wait_auth_secure_screen_and_taint() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    use async_trait::async_trait;

    use crate::{
        BoundingBox, DeviceCapabilities, DeviceDescriptor, DriverCommand, ElementRef,
        Goat2PhoneConfig, LockStateReport, Observation, ObservedElement, Orientation, PhoneDriver,
        Platform, PolicyContext, PolicyDecision, PolicyGuard, SnapshotId,
    };

    struct DenyAllPolicy;
    impl PolicyGuard for DenyAllPolicy {
        fn profile_name(&self) -> &str {
            "deny_all_test"
        }
        fn evaluate(&self, _ctx: &PolicyContext) -> PolicyDecision {
            PolicyDecision::Deny {
                code: "test_policy_denied".to_owned(),
                reason: "blocked by test policy".to_owned(),
            }
        }
    }

    struct ContractLiveDriver {
        events: Mutex<Vec<LiveInputEvent>>,
        unknown_on_move: AtomicBool,
        secure_screen: AtomicBool,
        obs_seq: AtomicUsize,
    }

    impl ContractLiveDriver {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
                unknown_on_move: AtomicBool::new(false),
                secure_screen: AtomicBool::new(false),
                obs_seq: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl PhoneDriver for ContractLiveDriver {
        fn platform(&self) -> Platform {
            Platform::PhysicalIos
        }
        fn capabilities(&self) -> DeviceCapabilities {
            DeviceCapabilities {
                platform: Platform::PhysicalIos,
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
            let n = self.obs_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let snap = SnapshotId::new(format!("snap-live-{n}")).unwrap();
            let secure = self.secure_screen.load(Ordering::SeqCst);
            Ok(Observation {
                device_id: device_id.to_owned(),
                snapshot_id: snap.clone(),
                platform: Platform::PhysicalIos,
                orientation: Orientation::Portrait,
                foreground_bundle: Some("com.example.bank".to_owned()),
                locked: Some(false),
                secure_screen_detected: secure,
                elements: vec![ObservedElement {
                    element_ref: ElementRef::new(snap, "@e1").unwrap(),
                    role: "secure_text_field".to_owned(),
                    label: "PIN".to_owned(),
                    value: None,
                    bounds: BoundingBox {
                        x: 50.0,
                        y: 50.0,
                        width: 100.0,
                        height: 40.0,
                    },
                    enabled: true,
                    is_secure: true,
                }],
            })
        }
        async fn send_command(
            &self,
            _device_id: &str,
            _command: DriverCommand,
            _control_epoch: u64,
        ) -> Result<ActionEffect, PhoneError> {
            Ok(ActionEffect::Done)
        }
        async fn release_hid(&self, _device_id: &str) -> Result<(), PhoneError> {
            Ok(())
        }
        async fn send_live_input(
            &self,
            _device_id: &str,
            event: LiveInputEvent,
            _control_epoch: u64,
        ) -> Result<ActionEffect, PhoneError> {
            self.events.lock().unwrap().push(event.clone());
            if matches!(event, LiveInputEvent::TouchMove { .. })
                && self.unknown_on_move.load(Ordering::SeqCst)
            {
                return Ok(ActionEffect::Unknown);
            }
            Ok(ActionEffect::Done)
        }
    }

    let desc = DeviceDescriptor {
        device_id: "ios-swipe-guard-1".to_owned(),
        host_id: "local".to_owned(),
        platform: Platform::PhysicalIos,
        name: "Contract iPhone".to_owned(),
        os_version: "27.3".to_owned(),
        transport: "usb".to_owned(),
        locked: Some(false),
        orientation: Orientation::Portrait,
        scale_factor: 3.0,
    };

    // 1) PolicyGuard denial blocks edge/place swipe BEFORE TouchBegin (nothing_sent = true).
    let denied_driver = Arc::new(ContractLiveDriver::new());
    let denied_adapter = Goat2PhoneAdapter::new(Goat2PhoneConfig {
        policy_guard: Some(Arc::new(DenyAllPolicy)),
        ..Goat2PhoneConfig::default()
    });
    denied_adapter
        .register_device_driver(desc.clone(), denied_driver.clone())
        .await;
    let lease = denied_adapter
        .claim_control(&desc.device_id, "op")
        .await
        .unwrap();
    let denied = denied_adapter
        .swipe_with_options(
            CommandTarget::with_epoch(&desc.device_id, lease.control_epoch),
            SwipeRequest {
                start_x: 200.0,
                start_y: 700.0,
                end_x: 200.0,
                end_y: 250.0,
                duration_ms: 80,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(denied.verdict, CommandVerdict::Refused);
    assert_eq!(denied.effect, ActionEffect::NotSent);
    assert!(denied.nothing_sent);
    assert!(denied_driver.events.lock().unwrap().is_empty());

    // 2) Endpoint on secure element, secure_screen_detected, wait_auth, and mid-swipe Unknown taint.
    let driver = Arc::new(ContractLiveDriver::new());
    let adapter = Goat2PhoneAdapter::new(Goat2PhoneConfig::default());
    adapter
        .register_device_driver(desc.clone(), driver.clone())
        .await;
    let lease = adapter.claim_control(&desc.device_id, "op").await.unwrap();
    let obs = adapter.observe(CommandTarget::new(&desc.device_id)).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);

    // Endpoint intersects secure PIN box -> refused NotSent before TouchBegin!
    let hit_secure = adapter
        .swipe_with_options(
            CommandTarget::with_epoch(&desc.device_id, lease.control_epoch),
            SwipeRequest {
                start_x: 300.0,
                start_y: 700.0,
                end_x: 80.0,
                end_y: 70.0,
                duration_ms: 80,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(hit_secure.verdict, CommandVerdict::Refused);
    assert!(hit_secure.nothing_sent);
    assert!(driver.events.lock().unwrap().is_empty());

    // Pending wait_auth blocks swipe_with_options before TouchBegin!
    let wait_issue = adapter
        .begin_wait_auth(&desc.device_id, "Face ID required", 5_000)
        .await
        .unwrap();
    let during_auth = adapter
        .swipe_with_options(
            CommandTarget::with_epoch(&desc.device_id, lease.control_epoch),
            SwipeRequest {
                start_x: 300.0,
                start_y: 700.0,
                end_x: 300.0,
                end_y: 300.0,
                duration_ms: 80,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(during_auth.verdict, CommandVerdict::Refused);
    assert!(during_auth.nothing_sent);
    assert!(driver.events.lock().unwrap().is_empty());
    let resumed = adapter
        .resume_wait_auth(
            &desc.device_id,
            wait_issue.host_resume_token.as_str(),
            &wait_issue.challenge.intent_digest,
        )
        .await;
    assert_eq!(resumed.verdict, CommandVerdict::Confirmed);

    // Mid-swipe ActionEffect::Unknown MUST cancel contact, taint session, and block further mutations!
    driver.unknown_on_move.store(true, Ordering::SeqCst);
    let unknown = adapter
        .swipe_with_options(
            CommandTarget::with_epoch(&desc.device_id, lease.control_epoch),
            SwipeRequest {
                start_x: 300.0,
                start_y: 700.0,
                end_x: 300.0,
                end_y: 300.0,
                duration_ms: 64,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(unknown.verdict, CommandVerdict::Unverifiable);
    assert_eq!(unknown.effect, ActionEffect::Unknown);
    assert!(!unknown.nothing_sent);
    assert!(adapter.is_tainted(&desc.device_id).await.unwrap());

    // Subsequent mutation is refused fail-closed while tainted.
    let blocked_after = adapter
        .act(
            CommandTarget::with_epoch(&desc.device_id, lease.control_epoch),
            PhoneCommand::Button {
                button: "home".to_owned(),
            },
        )
        .await;
    assert_eq!(blocked_after.verdict, CommandVerdict::Refused);
    assert!(blocked_after.nothing_sent);
}

/// A curtain snapshot cannot be taken while a transition is in progress, so a transition that
/// stored its state but has not bumped the epoch yet can never be read as "unchanged".
/// Raising and clearing again (ABA) always moves the epoch.
#[test]
fn privacy_curtain_snapshot_is_atomic_with_transitions_and_detects_aba() {
    use std::sync::mpsc;
    use std::time::Duration;

    let gate = std::sync::Arc::new(crate::PrivacyCurtainGate::new());
    let before = gate.snapshot("dev-1");
    assert!(!before.active);

    // Hold the transition lock as an in-progress transition would, then snapshot elsewhere.
    let in_progress = gate.lock_transitions();
    let (tx, rx) = mpsc::channel();
    let reader_gate = std::sync::Arc::clone(&gate);
    let reader = std::thread::spawn(move || {
        tx.send(reader_gate.snapshot("dev-1")).unwrap();
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(200)).is_err(),
        "snapshot must wait for the in-progress transition"
    );
    drop(in_progress);
    let after = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("snapshot completes once the transition ends");
    reader.join().unwrap();
    assert_eq!(after, before);

    gate.set_global_curtain(true);
    gate.set_global_curtain(false);
    drop(gate.acquire_device_hold("dev-1"));
    gate.set_observation_curtain("dev-1", true);
    gate.set_observation_curtain("dev-1", false);
    let aba = gate.snapshot("dev-1");
    assert!(!aba.active);
    assert_eq!(
        aba.epoch,
        before.epoch + 6,
        "every transition moves the epoch"
    );
}
