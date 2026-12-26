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
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let device_id = adapter.default_device_id().await.unwrap();
    let lease = adapter
        .claim_control(&device_id, "live-viewer")
        .await
        .unwrap();
    let obs = adapter
        .observe(CommandTarget::with_epoch(&device_id, lease.control_epoch))
        .await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);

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
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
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
                has_password_field: false,
                masked_regions: Vec::new(),
                viewport_width: Some(390.0),
                viewport_height: Some(844.0),
                keyboard_summary: None,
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
        scale_factor_estimated: false,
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
        crate::CurtainEpoch {
            global_epoch: before.epoch.global_epoch + 2,
            device_epoch: before.epoch.device_epoch + 4,
        },
        "every transition moves its epoch"
    );
}

// --- Host-held secret fills (phone.fillSecret with a host secret ref) ---

const HOST_SECRET: &str = "host-canary-731946";

struct HostHeldProvider {
    calls: std::sync::atomic::AtomicUsize,
    during:
        tokio::sync::Mutex<Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>>>,
}

impl HostHeldProvider {
    fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            calls: std::sync::atomic::AtomicUsize::new(0),
            during: tokio::sync::Mutex::new(None),
        })
    }
    fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl crate::SecretProvider for HostHeldProvider {
    fn provider_id(&self) -> &'static str {
        "test_host_refs"
    }
    fn requires_unlocked_device(&self) -> bool {
        true
    }
    async fn list_aliases(&self) -> Result<Vec<crate::SecretAliasMeta>, PhoneError> {
        Ok(Vec::new())
    }
    async fn resolve(
        &self,
        _handle: &crate::SecretHandle,
        _scope: &crate::SecretAccessScope,
    ) -> Result<crate::SecretValue, PhoneError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(during) = self.during.lock().await.take() {
            during.await;
        }
        Ok(crate::SecretValue::new(HOST_SECRET.to_owned()))
    }
}

fn secure_field() -> crate::ObservedElement {
    crate::ObservedElement {
        element_ref: crate::ElementRef::new(crate::SnapshotId("snap".into()), "@e1").unwrap(),
        role: "secure_text_field".to_owned(),
        label: "Password".to_owned(),
        value: None,
        bounds: crate::BoundingBox {
            x: 10.0,
            y: 10.0,
            width: 200.0,
            height: 40.0,
        },
        enabled: true,
        is_secure: true,
    }
}

fn fill_cmd() -> PhoneCommand {
    PhoneCommand::FillSecret {
        handle: crate::SecretHandle::new("secret-ref:0123456789abcdef0123456789abcdef").unwrap(),
        mode: crate::FillSecretMode::Text,
        snapshot_id: None,
        ref_id: None,
    }
}

/// Mock with control claimed and one observation taken; returns (adapter, driver, device, epoch).
async fn host_fill_setup(
    locked: bool,
    secure: bool,
    bundle: Option<&str>,
) -> (
    std::sync::Arc<Goat2PhoneAdapter>,
    std::sync::Arc<crate::MockPhoneDriver>,
    String,
    u64,
) {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    let adapter = std::sync::Arc::new(adapter);
    driver.set_locked(locked);
    if secure {
        driver.set_custom_elements(Some(vec![secure_field()]));
    }
    driver.set_foreground_bundle(bundle.map(str::to_owned));
    let device_id = adapter.default_device_id().await.unwrap();
    let lease = adapter.claim_control(&device_id, "op").await.unwrap();
    let obs = adapter
        .observe(CommandTarget::with_epoch(&device_id, lease.control_epoch))
        .await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    (adapter, driver, device_id, lease.control_epoch)
}

#[tokio::test]
async fn host_held_fill_types_into_an_unlocked_apps_secure_field_without_echo() {
    let (adapter, driver, device, epoch) =
        host_fill_setup(false, true, Some("com.example.bank")).await;
    let provider = HostHeldProvider::new();
    let receipt = adapter
        .act_with_secret_provider(
            CommandTarget::with_epoch(&device, epoch),
            fill_cmd(),
            provider.clone(),
        )
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Confirmed, "{receipt:?}");
    assert_eq!(receipt.effect, ActionEffect::Done);
    assert_eq!(provider.calls(), 1);
    assert_eq!(driver.filled_secret_sha256s().len(), 1);
    assert!(!format!("{receipt:?}").contains(HOST_SECRET));
    assert!(!receipt.detail.to_string().contains(HOST_SECRET));
}

#[tokio::test]
async fn host_held_fill_refuses_before_resolving_on_locked_insecure_unknown_or_browser_targets() {
    let cases: [(bool, bool, Option<&str>, &str); 5] = [
        (true, true, Some("com.example.bank"), "device_locked"),
        (
            false,
            false,
            Some("com.example.bank"),
            "no_secure_target_detected",
        ),
        (false, true, Some(""), "secret_destination_refused"),
        (
            false,
            true,
            Some("com.apple.mobilesafari"),
            "secret_destination_refused",
        ),
        (
            false,
            true,
            Some("com.android.chrome"),
            "secret_destination_refused",
        ),
    ];
    for (locked, secure, bundle, code) in cases {
        let (adapter, driver, device, epoch) = host_fill_setup(locked, secure, bundle).await;
        let provider = HostHeldProvider::new();
        let receipt = adapter
            .act_with_secret_provider(
                CommandTarget::with_epoch(&device, epoch),
                fill_cmd(),
                provider.clone(),
            )
            .await;
        assert_eq!(receipt.error_code.as_deref(), Some(code), "{bundle:?}");
        assert!(receipt.nothing_sent);
        assert_eq!(provider.calls(), 0, "{code}: refused before resolving");
        assert!(driver.filled_secret_sha256s().is_empty());
    }
}

#[tokio::test]
async fn host_held_fill_rechecks_control_after_resolving_and_sends_nothing_when_revoked() {
    let (adapter, driver, device, epoch) =
        host_fill_setup(false, true, Some("com.example.bank")).await;
    let provider = HostHeldProvider::new();
    let revoker = std::sync::Arc::clone(&adapter);
    let revoke_device = device.clone();
    *provider.during.lock().await = Some(Box::pin(async move {
        revoker.revoke_control(&revoke_device).await.unwrap();
    }));
    let receipt = adapter
        .act_with_secret_provider(
            CommandTarget::with_epoch(&device, epoch),
            fill_cmd(),
            provider.clone(),
        )
        .await;
    assert_eq!(provider.calls(), 1);
    assert_eq!(receipt.verdict, CommandVerdict::Refused, "{receipt:?}");
    assert!(receipt.nothing_sent);
    assert!(driver.filled_secret_sha256s().is_empty());
}

#[tokio::test]
async fn host_held_fill_rechecks_the_snapshot_after_resolving() {
    let (adapter, driver, device, epoch) =
        host_fill_setup(false, true, Some("com.example.bank")).await;
    let provider = HostHeldProvider::new();
    let observer = std::sync::Arc::clone(&adapter);
    let observe_device = device.clone();
    *provider.during.lock().await = Some(Box::pin(async move {
        observer
            .observe(CommandTarget::with_epoch(&observe_device, epoch))
            .await;
    }));
    let receipt = adapter
        .act_with_secret_provider(
            CommandTarget::with_epoch(&device, epoch),
            fill_cmd(),
            provider.clone(),
        )
        .await;
    assert_eq!(receipt.error_code.as_deref(), Some("stale_snapshot"));
    assert!(driver.filled_secret_sha256s().is_empty());
}

#[tokio::test]
async fn host_held_fill_never_passes_on_driver_error_text() {
    let (adapter, driver, device, epoch) =
        host_fill_setup(false, true, Some("com.example.bank")).await;
    driver.echo_secret_in_fill_error(true);
    let receipt = adapter
        .act_with_secret_provider(
            CommandTarget::with_epoch(&device, epoch),
            fill_cmd(),
            HostHeldProvider::new(),
        )
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Refused);
    assert_eq!(receipt.error_code.as_deref(), Some("invalid_argument"));
    assert!(!format!("{receipt:?}").contains(HOST_SECRET));
    assert!(!receipt.detail.to_string().contains(HOST_SECRET));
}

#[tokio::test]
async fn host_held_fill_refuses_sidecar_devices_before_resolving() {
    let adapter = Goat2PhoneAdapter::new(crate::Goat2PhoneConfig::default());
    let provider = HostHeldProvider::new();
    let receipt = adapter
        .act_with_secret_provider(
            CommandTarget::with_epoch("ios-sidecar-01", 1),
            fill_cmd(),
            provider.clone(),
        )
        .await;
    assert_eq!(receipt.error_code.as_deref(), Some("no_active_snapshot"));
    assert!(receipt.nothing_sent);
    assert_eq!(provider.calls(), 0);
}

#[tokio::test]
async fn sim11_and10_engine_describe_syncs_observed_orientation_and_includes_android_emulator() {
    use serde_json::json;

    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    let device_id = adapter.default_device_id().await.unwrap();

    // Initial describe reports Portrait and includes AndroidEmulator in driverCapabilities.
    let before = adapter.describe_summary(Some(&device_id)).await;
    assert_eq!(before["devices"][0]["orientation"], json!("portrait"));
    let caps = before["driverCapabilities"].as_array().unwrap();
    assert!(
        caps.iter()
            .any(|c| c["platform"] == json!("android_emulator")),
        "default driverCapabilities must include android_emulator (AND-10): {before}"
    );

    // After rotating to LandscapeLeft and observing, describe_summary reports landscape_left.
    driver.set_orientation(crate::Orientation::LandscapeLeft);
    let obs = adapter.observe(device_id.as_str()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(obs.detail["orientation"], json!("landscape_left"));

    let after = adapter.describe_summary(Some(&device_id)).await;
    assert_eq!(
        after["devices"][0]["orientation"],
        json!("landscape_left"),
        "describe_summary must reflect latest observed orientation (SIM-11): {after}"
    );
}

#[tokio::test]
async fn sim13_emergency_stop_device_isolates_device_a_from_device_b_while_all_stops_both() {
    use serde_json::json;

    let driver_a = std::sync::Arc::new(crate::MockPhoneDriver::new("sim-a"));
    driver_a.set_locked(false);
    let driver_b = std::sync::Arc::new(crate::MockPhoneDriver::new("usb-b"));
    driver_b.set_locked(false);

    let adapter = Goat2PhoneAdapter::with_mock(std::sync::Arc::clone(&driver_a));
    adapter
        .register_device_driver(driver_b.descriptor(), driver_b.clone())
        .await;

    let lease_a = adapter.claim_control("sim-a", "agent-a").await.unwrap();
    let lease_b = adapter.claim_control("usb-b", "agent-b").await.unwrap();
    assert_eq!(
        adapter.observe("sim-a").await.verdict,
        CommandVerdict::Confirmed
    );
    assert_eq!(
        adapter.observe("usb-b").await.verdict,
        CommandVerdict::Confirmed
    );

    // Scoped emergency stop on sim-a only.
    let report = adapter.emergency_stop_device("sim-a").await;
    assert_eq!(report.stopped_devices, 1);
    assert!(report.privacy_curtain_active);
    assert!(!adapter.privacy_curtain().is_global_curtain());
    assert!(adapter.privacy_curtain().is_active("sim-a"));
    assert!(!adapter.privacy_curtain().is_active("usb-b"));
    assert!(driver_a.release_hid_count() >= 1);
    assert!(driver_a.stop_streams_count() >= 1);
    assert_eq!(driver_b.release_hid_count(), 0);
    assert_eq!(driver_b.stop_streams_count(), 0);

    // sim-a is blocked, usb-b continues acting normally.
    let blocked_a = adapter
        .act(
            CommandTarget::with_epoch("sim-a", lease_a.control_epoch),
            PhoneCommand::Tap {
                ref_id: "@e2".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(blocked_a.verdict, CommandVerdict::Refused);
    assert!(blocked_a.nothing_sent);

    let ok_b = adapter
        .act(
            CommandTarget::with_epoch("usb-b", lease_b.control_epoch),
            PhoneCommand::Tap {
                ref_id: "@e2".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(ok_b.verdict, CommandVerdict::Confirmed, "{ok_b:?}");
    assert_eq!(driver_b.tapped_refs(), vec!["@e2".to_owned()]);

    // describe_summary reflects per-device emergencyStopped accurately.
    assert_eq!(
        adapter.describe_summary(Some("sim-a")).await["emergencyStopped"],
        json!(true)
    );
    assert_eq!(
        adapter.describe_summary(Some("usb-b")).await["emergencyStopped"],
        json!(false)
    );

    // Resuming sim-a clears its per-device curtain & emergency stop so it can re-claim control.
    adapter.resume("sim-a").await.unwrap();
    assert!(!adapter.privacy_curtain().is_active("sim-a"));
    let reclaimed_a = adapter.claim_control("sim-a", "agent-a").await.unwrap();
    assert!(reclaimed_a.control_epoch > lease_a.control_epoch);

    // Explicit global emergency_stop_all stops both devices and raises global curtain.
    let all_report = adapter.emergency_stop_all().await;
    assert_eq!(all_report.stopped_devices, 2);
    assert!(all_report.privacy_curtain_active);
    assert!(adapter.privacy_curtain().is_global_curtain());
    assert!(driver_b.release_hid_count() >= 1);
    assert!(driver_b.stop_streams_count() >= 1);

    // R1-P1 #2: Partial resume of sim-a after emergency_stop_all() demotes the global stop &
    // curtain onto still-stopped usb-b, so sim-a is immediately usable while usb-b stays blocked.
    adapter.resume("sim-a").await.unwrap();
    assert!(!adapter.privacy_curtain().is_global_curtain());
    assert!(!adapter.privacy_curtain().is_active("sim-a"));
    assert!(adapter.privacy_curtain().is_active("usb-b"));
    assert_eq!(
        adapter.describe_summary(Some("sim-a")).await["emergencyStopped"],
        json!(false)
    );
    assert_eq!(
        adapter.describe_summary(Some("usb-b")).await["emergencyStopped"],
        json!(true)
    );
    let lease_a2 = adapter.claim_control("sim-a", "agent-a").await.unwrap();
    assert_eq!(
        adapter.observe("sim-a").await.verdict,
        CommandVerdict::Confirmed
    );
    let tap_a2 = adapter
        .act(
            CommandTarget::with_epoch("sim-a", lease_a2.control_epoch),
            PhoneCommand::Tap {
                ref_id: "@e2".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(tap_a2.verdict, CommandVerdict::Confirmed, "{tap_a2:?}");
    assert!(
        adapter.claim_control("usb-b", "agent-b").await.is_err(),
        "unresumed usb-b must remain paused after partial resume of sim-a"
    );
}

/// #6618: pausing a device through the engine/adapter pause path must surface in
/// `is_device_stopped` (so DeviceService UI and `describe()` agree with the lock), refuse
/// `claim_control` with `control_paused`, and clear only on explicit resume.
#[tokio::test]
async fn adapter_pause_surfaces_in_is_device_stopped_until_resumed_and_preserves_estop() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let dev = "mock-ios-01";

    assert!(!adapter.is_device_stopped(dev));
    let _lease = adapter.claim_control(dev, "agent-1").await.unwrap();

    adapter.pause(dev).await.expect("pause must succeed");
    assert!(
        adapter.is_device_stopped(dev),
        "engine pause must surface in is_device_stopped so UI/describe never disagree with lock"
    );
    let err = adapter
        .claim_control(dev, "agent-2")
        .await
        .expect_err("paused device must reject claim_control");
    assert_eq!(err.error_code(), "control_paused");

    adapter.resume(dev).await.expect("resume must succeed");
    assert!(
        !adapter.is_device_stopped(dev),
        "explicit resume must clear paused visibility"
    );
    let lease2 = adapter
        .claim_control(dev, "agent-2")
        .await
        .expect("claim_control must succeed after resume");
    assert!(lease2.control_epoch > 0);
}

/// R1-P1 regressions (#6618):
/// 1) Read-only pause latching is strictly monotonic: an active pause is never cleared until
///    explicit resume.
/// 2) `emergency_stop_device` on an unregistered sidecar device when no sidecar is active must
///    not wedge `engine.paused_devices` or spawn a sidecar on `resume_device_best_effort`.
#[tokio::test]
async fn r1_p1_monotonic_pause_latch_and_unregistered_device_best_effort_resume() {
    // 1) Unregistered device emergency stop with no active sidecar -> best-effort resume clears cleanly.
    let adapter = Goat2PhoneAdapter::default();
    let dev = "emulator-5554";
    let _report = adapter.emergency_stop_device(dev).await;
    assert!(adapter.is_device_stopped(dev));
    assert!(
        !adapter.command_engine().is_device_paused(dev),
        "unregistered device must not be wedged in CommandEngine::paused_devices"
    );
    let resumed = adapter
        .resume_device_best_effort(dev)
        .await
        .expect("resume_device_best_effort must succeed without spawning sidecar");
    assert!(resumed);
    assert!(
        !adapter.has_active_sidecar().await,
        "resume_device_best_effort must not spawn an unsolicited sidecar"
    );
    assert!(
        !adapter.is_device_stopped(dev),
        "best-effort resume must clear paused visibility completely"
    );

    // 2) Sidecar pause latch is monotonic until explicit resume.
    adapter.latch_sidecar_paused(dev);
    assert!(adapter.is_device_stopped(dev));
    // Re-latching is idempotent; explicit resume clears it.
    adapter.latch_sidecar_paused(dev);
    assert!(adapter.is_device_stopped(dev));
    adapter.resume_device_best_effort(dev).await.unwrap();
    assert!(!adapter.is_device_stopped(dev));
}
