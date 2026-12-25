//! Remote Phone Use (S6 / 6C-3): routing on the sending host and admission on the owner.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::live_access::{LiveAccessMode, RemoteLiveAccess};
use goat2_contracts::remote_phone::{
    RemoteDeviceClass, RemotePhoneEffect, RemotePhoneImage, RemotePhoneMethod, RemotePhoneOutcome,
    RemotePhoneRequest,
};
use goat2_contracts::{RunId, ThreadId};
use goat2_host_kit::live_access::LiveAccessFence;
use serde_json::{Value, json};

use super::*;
use crate::screen::phone_port::{
    AppImage, AppLimits, Effect, PhoneControlLease, PhoneReadiness, PhoneReply,
};

// ------------------------------------------------------------------ fakes

/// One call the fake engine saw: method, caller thread, binding, "no secret store", arguments.
type SeenCall = (PhoneMethod, ThreadId, Option<PhoneBinding>, bool, Value);
/// The fake transport's answer for one request.
type Answer = Box<
    dyn Fn(&RemotePhoneRequest) -> Result<RemotePhoneOutcome, RemotePhoneTransportError>
        + Send
        + Sync,
>;

/// Records every call; binds the asked device (or "sim-1"); input is Started, reads NotSent.
#[derive(Default)]
struct FakeEngine {
    calls: Mutex<Vec<SeenCall>>,
    during: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    not_ready: bool,
    /// The device's control lease: set by a claim (owner `screen-cell:<thread>`, epoch 7).
    lease: Mutex<Option<PhoneControlLease>>,
}

#[async_trait]
impl PhoneEngine for FakeEngine {
    async fn readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
        if self.not_ready {
            PhoneReadiness::NotReady {
                code: "device_support_disabled",
                next_step: "off",
            }
        } else {
            PhoneReadiness::Ready
        }
    }

    async fn call(
        &self,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.calls.lock().unwrap().push((
            method,
            ctx.thread.clone(),
            ctx.binding.clone(),
            ctx.secret_requests.is_none(),
            args.clone(),
        ));
        if let Some(hook) = self.during.lock().unwrap().as_ref() {
            hook();
        }
        if method == PhoneMethod::PhoneClaimControl {
            *self.lease.lock().unwrap() = Some(PhoneControlLease {
                owner: Some(format!("screen-cell:{}", ctx.thread.as_str())),
                control_epoch: 7,
            });
        }
        let lease = self.lease.lock().unwrap().clone();
        let input = method.is_effecting();
        let value = match method {
            PhoneMethod::PhoneBind => {
                let id = args["deviceId"]
                    .as_str()
                    .filter(|d| *d != "auto")
                    .unwrap_or("sim-1");
                json!({"deviceId": id, "binding": {"deviceId": id, "controlEpoch": null},
                    "control": lease.map(|l| json!({"owner": l.owner, "controlEpoch": l.control_epoch, "allowControl": true}))})
            }
            _ => json!({"ok": true, "imageRef": "img-1"}),
        };
        let image =
            (method == PhoneMethod::PhoneObserve && args["screenshot"] == true).then(|| AppImage {
                image_ref: "img-1".into(),
                mime_type: "image/png",
                bytes: vec![1, 2, 3],
            });
        Ok(PhoneReply {
            value,
            effect: if input {
                Effect::Started
            } else {
                Effect::NotSent
            },
            image,
        })
    }

    async fn emergency_stop_all(&self) -> Value {
        json!({})
    }

    async fn control_lease(&self, _device_id: &str) -> Option<PhoneControlLease> {
        self.lease.lock().unwrap().clone()
    }
}

/// Answers each request with what `answer` builds; `me` names this machine.
struct FakeTransport {
    sent: Mutex<Vec<(String, ThreadId, RemotePhoneRequest)>>,
    answer: Answer,
}

impl FakeTransport {
    fn ok() -> Arc<Self> {
        Self::answering(|req| {
            Ok(RemotePhoneOutcome::Ok {
                value: match req.method {
                    RemotePhoneMethod::Bind => {
                        json!({"deviceId": "sim-b", "binding": {"deviceId": "sim-b", "controlEpoch": 4}})
                    }
                    _ => json!({"ok": true, "imageRef": "img-9"}),
                },
                effect: if req.method.is_input() {
                    RemotePhoneEffect::Started
                } else {
                    RemotePhoneEffect::NotSent
                },
                image: (req.method == RemotePhoneMethod::Observe).then(|| RemotePhoneImage {
                    image_ref: "img-9".into(),
                    mime_type: "image/png".into(),
                    data: "AQID".into(),
                }),
            })
        })
    }

    fn answering(
        answer: impl Fn(&RemotePhoneRequest) -> Result<RemotePhoneOutcome, RemotePhoneTransportError>
        + Send
        + Sync
        + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            sent: Mutex::new(Vec::new()),
            answer: Box::new(answer),
        })
    }
}

#[async_trait]
impl RemotePhoneTransport for FakeTransport {
    fn resolve(&self, host: &str) -> Result<Option<String>, PhoneError> {
        Ok((host != "me").then(|| host.to_owned()))
    }

    async fn call(
        &self,
        peer: &str,
        caller: &ThreadId,
        request: RemotePhoneRequest,
        _deadline: tokio::time::Instant,
    ) -> Result<RemotePhoneOutcome, RemotePhoneTransportError> {
        let answer = (self.answer)(&request);
        self.sent
            .lock()
            .unwrap()
            .push((peer.to_owned(), caller.clone(), request));
        answer
    }
}

fn ctx(binding: Option<PhoneBinding>) -> PhoneCallCtx {
    PhoneCallCtx {
        thread: ThreadId::new("thr_caller"),
        run_id: RunId::new("run-1"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding,
        target_ref: Some(json!({"kind": "phone", "id": "phone-1", "generation": 1})),
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    }
}

fn remote_binding() -> PhoneBinding {
    PhoneBinding {
        device_id: "sim-b".into(),
        control_epoch: Some(4),
        host: Some("mac-b".into()),
    }
}

fn router(
    local: Option<Arc<FakeEngine>>,
    transport: Option<Arc<FakeTransport>>,
) -> RoutingPhoneEngine {
    let engine = RoutingPhoneEngine::new(local.map(|l| l as Arc<dyn PhoneEngine>));
    if let Some(t) = transport {
        engine.attach_remote_transport(t);
    }
    engine
}

// ------------------------------------------------------------------ sending host

#[tokio::test]
async fn a_bind_with_host_goes_to_the_peer_and_the_binding_keeps_it() {
    let local = Arc::new(FakeEngine::default());
    let transport = FakeTransport::ok();
    let engine = router(Some(local.clone()), Some(transport.clone()));

    let bound = engine
        .call(
            ctx(None),
            PhoneMethod::PhoneBind,
            json!({"deviceId": "auto", "host": "mac-b"}),
        )
        .await
        .unwrap();
    assert_eq!(bound.value["host"], "mac-b");
    let binding: PhoneBinding = serde_json::from_value(bound.value["binding"].clone()).unwrap();
    assert_eq!(binding, remote_binding());

    let observed = engine
        .call(
            ctx(Some(binding.clone())),
            PhoneMethod::PhoneObserve,
            json!({"screenshot": true}),
        )
        .await
        .unwrap();
    assert_eq!(observed.image.as_ref().unwrap().bytes, vec![1, 2, 3]);
    assert_eq!(
        observed.value["targetRef"]["generation"], 2,
        "{}",
        observed.value
    );
    engine
        .call(
            ctx(Some(binding)),
            PhoneMethod::PhoneTap,
            json!({"x": 1, "y": 2}),
        )
        .await
        .unwrap();

    assert!(
        local.calls.lock().unwrap().is_empty(),
        "nothing ran on this host"
    );
    let sent = transport.sent.lock().unwrap();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0].0, "mac-b");
    assert_eq!(sent[0].1.as_str(), "thr_caller");
    assert_eq!(sent[0].2.method, RemotePhoneMethod::Bind);
    assert!(
        !sent[0].2.args.contains_key("host"),
        "host is routing, not a device argument"
    );
    assert_eq!(sent[2].2.method, RemotePhoneMethod::Tap);
    assert_eq!(sent[2].2.device_id.as_deref(), Some("sim-b"));
    assert_eq!(sent[2].2.control_epoch, Some(4));
}

#[tokio::test]
async fn a_host_naming_this_machine_binds_here() {
    let local = Arc::new(FakeEngine::default());
    let transport = FakeTransport::ok();
    let engine = router(Some(local.clone()), Some(transport.clone()));
    let bound = engine
        .call(
            ctx(None),
            PhoneMethod::PhoneBind,
            json!({"deviceId": "sim-a", "host": "me"}),
        )
        .await
        .unwrap();
    assert_eq!(bound.value["deviceId"], "sim-a");
    assert!(bound.value.get("host").is_none());
    let calls = local.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].4.get("host").is_none(), "{}", calls[0].4);
    assert!(transport.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn local_calls_keep_this_hosts_readiness_and_no_engine_means_unavailable() {
    let local = Arc::new(FakeEngine {
        not_ready: true,
        ..Default::default()
    });
    let engine = router(Some(local.clone()), Some(FakeTransport::ok()));
    // The cell gate defers to the per-call check once a remote route exists.
    assert_eq!(
        engine.readiness(&ThreadId::new("t")).await,
        PhoneReadiness::Ready
    );
    let err = engine
        .call(
            ctx(None),
            PhoneMethod::PhoneBind,
            json!({"deviceId": "auto"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "device_support_disabled");
    assert!(err.nothing_sent());
    assert!(local.calls.lock().unwrap().is_empty());
    // ...and a remote bind is the owner's to admit, so it still goes out.
    assert!(
        engine
            .call(ctx(None), PhoneMethod::PhoneBind, json!({"host": "mac-b"}))
            .await
            .is_ok()
    );

    let bare = router(None, None);
    assert!(matches!(
        bare.readiness(&ThreadId::new("t")).await,
        PhoneReadiness::NotReady {
            code: "phone_unavailable",
            ..
        }
    ));
    let err = bare
        .call(ctx(None), PhoneMethod::PhoneBind, json!({"host": "mac-b"}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "remote_phone_unavailable");
    assert!(err.nothing_sent());
}

#[tokio::test]
async fn fill_secret_and_wait_auth_never_reach_another_machine() {
    // INV-4 negative: a remote binding's fillSecret is refused before any dial.
    let transport = FakeTransport::ok();
    let engine = router(
        Some(Arc::new(FakeEngine::default())),
        Some(transport.clone()),
    );
    for (method, args, code) in [
        (
            PhoneMethod::PhoneFillSecret,
            json!({"handle": {"ref": "secret:bank"}, "mode": "keypad"}),
            "secret_fill_remote_refused",
        ),
        (
            PhoneMethod::PhoneWaitAuth,
            json!({"reason": "unlock"}),
            "remote_phone_unsupported",
        ),
        (
            PhoneMethod::PhoneEmergencyStop,
            json!({"all": true}),
            "remote_phone_unsupported",
        ),
    ] {
        let err = engine
            .call(ctx(Some(remote_binding())), method, args)
            .await
            .unwrap_err();
        assert_eq!(err.code(), code, "{method:?}");
        assert!(err.nothing_sent(), "{method:?}");
    }
    assert!(
        transport.sent.lock().unwrap().is_empty(),
        "nothing was sent"
    );
    assert!(remote_method(PhoneMethod::PhoneFillSecret).is_err());
    for method in PhoneMethod::ALL {
        if let Ok(remote) = remote_method(method) {
            assert_eq!(remote.cell_wire_name(), method.wire_name());
        }
    }
}

#[tokio::test]
async fn a_lost_answer_is_unknown_for_input_and_not_sent_for_reads() {
    let after_send = FakeTransport::answering(|_| {
        Err(RemotePhoneTransportError {
            sent: true,
            code: "peer_unreachable",
        })
    });
    let engine = router(None, Some(after_send));
    let tap = engine
        .call(
            ctx(Some(remote_binding())),
            PhoneMethod::PhoneTap,
            json!({"x": 1, "y": 1}),
        )
        .await
        .unwrap_err();
    assert_eq!(tap.effect(), Effect::Unknown, "input may have landed");
    let read = engine
        .call(
            ctx(Some(remote_binding())),
            PhoneMethod::PhoneObserve,
            json!({}),
        )
        .await
        .unwrap_err();
    assert!(read.nothing_sent());

    let before_send = FakeTransport::answering(|_| {
        Err(RemotePhoneTransportError {
            sent: false,
            code: "remote_outdated",
        })
    });
    let engine = router(None, Some(before_send));
    let tap = engine
        .call(
            ctx(Some(remote_binding())),
            PhoneMethod::PhoneTap,
            json!({"x": 1, "y": 1}),
        )
        .await
        .unwrap_err();
    assert_eq!(tap.code(), "remote_outdated");
    assert!(tap.nothing_sent());
}

#[tokio::test]
async fn the_owners_refusal_keeps_its_code_and_effect() {
    let transport = FakeTransport::answering(|_| {
        Ok(RemotePhoneOutcome::Refused {
            code: "live_access_view_only".into(),
            message: "view only".into(),
            next_step: Some("ask the owner".into()),
            effect: RemotePhoneEffect::NotSent,
            raw_code: None,
            detail: Some("Not A Token".into()),
            recovery_action: None,
            retry_after_ms: Some(1500),
        })
    });
    let engine = router(None, Some(transport));
    let err = engine
        .call(
            ctx(Some(remote_binding())),
            PhoneMethod::PhoneTap,
            json!({"x": 1, "y": 1}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "live_access_view_only");
    // The owner's "a person is using the phone, retry after" reaches the agent.
    assert_eq!(err.retry_after_ms(), Some(1500));
    // This host's own fixed texts: another machine's message never becomes one.
    assert!(
        err.message().contains("Remote access: View"),
        "{}",
        err.message()
    );
    assert_ne!(err.next_step(), Some("ask the owner"));
    assert_eq!(err.detail().unwrap().as_str(), "driver_refused_unknown");
    assert!(err.nothing_sent());

    let odd = FakeTransport::answering(|_| {
        Ok(RemotePhoneOutcome::Refused {
            code: "Bad Code!".into(),
            message: "line\nbreak".into(),
            next_step: None,
            effect: RemotePhoneEffect::Unknown,
            raw_code: None,
            detail: None,
            recovery_action: None,
            retry_after_ms: None,
        })
    });
    let err = router(None, Some(odd))
        .call(
            ctx(Some(remote_binding())),
            PhoneMethod::PhoneTap,
            json!({"x": 1, "y": 1}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "remote_phone_refused");
    assert!(!err.message().contains('\n'));
    assert_eq!(err.effect(), Effect::Unknown);
}

// ------------------------------------------------------------------ owner

#[derive(Default)]
struct Classes {
    rows: Vec<(&'static str, RemoteDeviceClass)>,
    skill_off: bool,
    on_lookup: Option<Box<dyn Fn() + Send + Sync>>,
}

#[async_trait]
impl RemotePhoneOwner for Classes {
    async fn device_class(&self, device_id: &str) -> RemoteDeviceClass {
        if let Some(hook) = self.on_lookup.as_ref() {
            hook();
        }
        self.rows
            .iter()
            .find(|(id, _)| *id == device_id)
            .map_or(RemoteDeviceClass::Unknown, |(_, c)| *c)
    }

    async fn default_virtual_device(&self) -> Option<String> {
        self.rows
            .iter()
            .find(|(_, c)| *c == RemoteDeviceClass::Virtual)
            .map(|(id, _)| (*id).to_owned())
    }

    fn phone_use_disabled(&self) -> bool {
        self.skill_off
    }
}

fn owner() -> Classes {
    Classes {
        rows: vec![
            (
                "iphone",
                RemoteDeviceClass::Physical {
                    remote_allowed: false,
                },
            ),
            ("sim-1", RemoteDeviceClass::Virtual),
            (
                "pixel",
                RemoteDeviceClass::Physical {
                    remote_allowed: true,
                },
            ),
        ],
        ..Default::default()
    }
}

fn fence(mode: LiveAccessMode) -> LiveAccessFence {
    LiveAccessFence::new(RemoteLiveAccess {
        devices: mode,
        ..Default::default()
    })
}

fn caller() -> RemotePhoneCaller {
    RemotePhoneCaller {
        node_id: "node-a".into(),
        thread_id: ThreadId::new("thr_caller"),
    }
}

fn req(method: RemotePhoneMethod, device: Option<&str>, args: Value) -> RemotePhoneRequest {
    RemotePhoneRequest {
        method,
        device_id: device.map(str::to_owned),
        control_epoch: None,
        args: args.as_object().cloned().unwrap_or_default(),
        image_bytes: 1 << 20,
        return_bytes: 64 * 1024,
        tree_bytes: 64 * 1024,
        timeout_ms: 5000,
    }
}

fn code(outcome: &RemotePhoneOutcome) -> &str {
    match outcome {
        RemotePhoneOutcome::Refused { code, .. } => code,
        RemotePhoneOutcome::Ok { .. } => "ok",
    }
}

async fn serve(
    engine: &FakeEngine,
    mode: Option<LiveAccessMode>,
    r: RemotePhoneRequest,
) -> RemotePhoneOutcome {
    let fence = mode.map(fence);
    serve_remote_phone_call(engine, &owner(), fence.as_ref(), &caller(), r).await
}

#[tokio::test]
async fn off_refuses_everything_but_stopping_and_giving_back() {
    let engine = FakeEngine::default();
    let off = Some(LiveAccessMode::Off);
    for r in [
        req(RemotePhoneMethod::Bind, None, json!({"deviceId": "sim-1"})),
        req(RemotePhoneMethod::Observe, Some("sim-1"), json!({})),
        req(
            RemotePhoneMethod::Tap,
            Some("sim-1"),
            json!({"x": 1, "y": 1}),
        ),
    ] {
        assert_eq!(code(&serve(&engine, off, r).await), "live_access_off");
    }
    assert!(engine.calls.lock().unwrap().is_empty(), "nothing ran");
    for m in [
        RemotePhoneMethod::ReleaseHid,
        RemotePhoneMethod::ReleaseControl,
        RemotePhoneMethod::EmergencyStop,
    ] {
        assert_eq!(
            code(&serve(&engine, off, req(m, Some("sim-1"), json!({}))).await),
            "ok"
        );
    }
}

#[tokio::test]
async fn view_reads_and_refuses_input_control_does_both() {
    let engine = FakeEngine::default();
    let view = Some(LiveAccessMode::View);
    let bound = serve(
        &engine,
        view,
        req(RemotePhoneMethod::Bind, None, json!({"deviceId": "auto"})),
    )
    .await;
    assert_eq!(code(&bound), "ok");
    let observed = serve(
        &engine,
        view,
        req(
            RemotePhoneMethod::Observe,
            Some("sim-1"),
            json!({"screenshot": true}),
        ),
    )
    .await;
    match &observed {
        RemotePhoneOutcome::Ok { image, effect, .. } => {
            assert_eq!(image.as_ref().unwrap().data, "AQID");
            assert_eq!(*effect, RemotePhoneEffect::NotSent);
        }
        other => panic!("{other:?}"),
    }
    for m in [
        RemotePhoneMethod::Tap,
        RemotePhoneMethod::ClaimControl,
        RemotePhoneMethod::OpenApp,
    ] {
        let args = match m {
            RemotePhoneMethod::Tap => json!({"x": 1, "y": 1}),
            RemotePhoneMethod::OpenApp => json!({"bundleId": "com.apple.Preferences"}),
            _ => json!({}),
        };
        assert_eq!(
            code(&serve(&engine, view, req(m, Some("sim-1"), args)).await),
            "live_access_view_only"
        );
    }
    assert_eq!(
        engine.calls.lock().unwrap().len(),
        2,
        "only the bind and the observe ran"
    );

    let control = Some(LiveAccessMode::Control);
    let claim = req(RemotePhoneMethod::ClaimControl, Some("sim-1"), json!({}));
    assert_eq!(code(&serve(&engine, control, claim).await), "ok");
    let tapped = serve(
        &engine,
        control,
        req(
            RemotePhoneMethod::Tap,
            Some("sim-1"),
            json!({"x": 1, "y": 1}),
        ),
    )
    .await;
    assert!(
        matches!(
            tapped,
            RemotePhoneOutcome::Ok {
                effect: RemotePhoneEffect::Started,
                ..
            }
        ),
        "{tapped:?}"
    );
    let calls = engine.calls.lock().unwrap();
    let (method, thread, binding, no_secrets, _) = calls.last().unwrap();
    assert_eq!(*method, PhoneMethod::PhoneTap);
    assert_eq!(
        thread.as_str(),
        "peer:node-a:thr_caller",
        "leases are the remote caller's own"
    );
    assert_eq!(binding.as_ref().unwrap().device_id, "sim-1");
    assert!(
        *no_secrets,
        "INV-4: the owner's call never holds a secret store"
    );
}

#[tokio::test]
async fn physical_phones_fail_closed_unless_the_owner_allows_them() {
    let engine = FakeEngine::default();
    let control = Some(LiveAccessMode::Control);
    // A bind naming a physical phone is refused before the engine runs.
    let bound = serve(
        &engine,
        control,
        req(RemotePhoneMethod::Bind, None, json!({"deviceId": "iphone"})),
    )
    .await;
    assert_eq!(code(&bound), "remote_physical_phone_refused");
    // Nor is it read, driven, stopped or released from another machine.
    for m in [
        RemotePhoneMethod::Tap,
        RemotePhoneMethod::Observe,
        RemotePhoneMethod::EmergencyStop,
        RemotePhoneMethod::ReleaseHid,
    ] {
        let args = if m == RemotePhoneMethod::Tap {
            json!({"x": 1, "y": 1})
        } else {
            json!({})
        };
        assert_eq!(
            code(&serve(&engine, control, req(m, Some("iphone"), args)).await),
            "remote_physical_phone_refused"
        );
    }
    assert!(engine.calls.lock().unwrap().is_empty());
    // `auto` picks a simulator or emulator, never the physical phone listed first.
    let auto = serve(
        &engine,
        control,
        req(RemotePhoneMethod::Bind, None, json!({})),
    )
    .await;
    match &auto {
        RemotePhoneOutcome::Ok { value, .. } => assert_eq!(value["deviceId"], "sim-1"),
        other => panic!("{other:?}"),
    }
    assert_eq!(engine.calls.lock().unwrap()[0].4["deviceId"], "sim-1");
    // A phone the device service does not list is refused too.
    assert_eq!(
        code(
            &serve(
                &engine,
                control,
                req(
                    RemotePhoneMethod::Tap,
                    Some("ghost"),
                    json!({"x": 1, "y": 1})
                )
            )
            .await
        ),
        "device_not_found"
    );
    let bound = serve(
        &engine,
        control,
        req(RemotePhoneMethod::Bind, None, json!({"deviceId": "ghost"})),
    )
    .await;
    assert_eq!(code(&bound), "device_not_found");
    // The owner's switch lets a physical phone through.
    let claim = req(RemotePhoneMethod::ClaimControl, Some("pixel"), json!({}));
    assert_eq!(code(&serve(&engine, control, claim).await), "ok");
    assert_eq!(
        code(
            &serve(
                &engine,
                control,
                req(RemotePhoneMethod::Bind, None, json!({"deviceId": "pixel"}))
            )
            .await
        ),
        "ok"
    );
    assert_eq!(
        code(
            &serve(
                &engine,
                control,
                req(
                    RemotePhoneMethod::Tap,
                    Some("pixel"),
                    json!({"x": 1, "y": 1})
                )
            )
            .await
        ),
        "ok"
    );
}

#[tokio::test]
async fn no_fence_no_service_and_a_read_lowered_midway_is_dropped() {
    let engine = FakeEngine::default();
    assert_eq!(
        code(
            &serve(
                &engine,
                None,
                req(RemotePhoneMethod::Observe, Some("sim-1"), json!({}))
            )
            .await
        ),
        "remote_phone_unavailable"
    );
    assert_eq!(
        code(
            &serve(
                &engine,
                Some(LiveAccessMode::Control),
                req(
                    RemotePhoneMethod::Tap,
                    Some("sim-1"),
                    json!({"secret": "x"})
                )
            )
            .await
        ),
        "remote_phone_unknown_arg"
    );

    let live = fence(LiveAccessMode::Control);
    let lower = live.clone();
    let engine = FakeEngine::default();
    *engine.during.lock().unwrap() = Some(Box::new(move || {
        lower.set(RemoteLiveAccess {
            devices: LiveAccessMode::View,
            ..Default::default()
        });
    }));
    let read = serve_remote_phone_call(
        &engine,
        &owner(),
        Some(&live),
        &caller(),
        req(
            RemotePhoneMethod::Observe,
            Some("sim-1"),
            json!({"screenshot": true}),
        ),
    )
    .await;
    assert_eq!(
        code(&read),
        "live_access_revoked",
        "the picture taken during the lowering is dropped"
    );
}

/// A log and a setting that is only read need control, but they are still data of the phone.
#[tokio::test]
async fn a_log_read_while_access_ends_is_dropped() {
    for (method, args, wanted) in [
        (
            RemotePhoneMethod::Syslog,
            json!({"bundleId": "com.example.app"}),
            "live_access_view_only",
        ),
        (RemotePhoneMethod::Dnd, json!({}), "live_access_view_only"),
        (
            RemotePhoneMethod::Voiceover,
            json!({}),
            "live_access_view_only",
        ),
        // This one has happened, so its answer is the truth about the phone.
        (RemotePhoneMethod::Dnd, json!({"enabled": true}), "ok"),
    ] {
        let live = fence(LiveAccessMode::Control);
        let lower = live.clone();
        let engine = FakeEngine::default();
        *engine.lease.lock().unwrap() = Some(PhoneControlLease {
            owner: Some("screen-cell:peer:node-a:thr_caller".into()),
            control_epoch: 3,
        });
        *engine.during.lock().unwrap() = Some(Box::new(move || {
            lower.set(RemoteLiveAccess {
                devices: LiveAccessMode::View,
                ..Default::default()
            });
        }));
        let request = req(method, Some("sim-1"), args.clone());
        let reply =
            serve_remote_phone_call(&engine, &owner(), Some(&live), &caller(), request).await;
        assert_eq!(code(&reply), wanted, "{method:?} {args}");
    }
}

#[tokio::test]
async fn a_setting_changes_only_under_the_callers_own_lease() {
    for method in [RemotePhoneMethod::Dnd, RemotePhoneMethod::Voiceover] {
        let engine = FakeEngine::default();
        *engine.lease.lock().unwrap() = Some(PhoneControlLease {
            owner: Some("screen-cell:somebody".into()),
            control_epoch: 3,
        });
        let request = req(method, Some("sim-1"), json!({"enabled": true}));
        let reply = serve(&engine, Some(LiveAccessMode::Control), request).await;
        assert_ne!(code(&reply), "ok", "{method:?}");
        assert!(engine.calls.lock().unwrap().is_empty(), "{method:?}");
    }
}

#[tokio::test]
async fn a_lowering_during_the_checks_refuses_input_before_the_engine() {
    let live = fence(LiveAccessMode::Control);
    let lower = live.clone();
    let owner = Classes {
        on_lookup: Some(Box::new(move || {
            lower.set(RemoteLiveAccess {
                devices: LiveAccessMode::View,
                ..Default::default()
            });
        })),
        ..owner()
    };
    let engine = FakeEngine::default();
    // The caller holds its lease, so only the lowering can refuse the tap.
    *engine.lease.lock().unwrap() = Some(PhoneControlLease {
        owner: Some("screen-cell:peer:node-a:thr_caller".into()),
        control_epoch: 3,
    });
    let tap = serve_remote_phone_call(
        &engine,
        &owner,
        Some(&live),
        &caller(),
        req(
            RemotePhoneMethod::Tap,
            Some("sim-1"),
            json!({"x": 1, "y": 1}),
        ),
    )
    .await;
    assert_eq!(code(&tap), "live_access_view_only");
    assert!(matches!(
        tap,
        RemotePhoneOutcome::Refused {
            effect: RemotePhoneEffect::NotSent,
            ..
        }
    ));
    assert!(
        engine.calls.lock().unwrap().is_empty(),
        "nothing reached the phone"
    );
}

#[tokio::test]
async fn the_owners_phone_use_switch_and_odd_caller_ids_refuse() {
    let engine = FakeEngine::default();
    let fence = fence(LiveAccessMode::Control);
    let off = Classes {
        skill_off: true,
        ..owner()
    };
    let r = req(RemotePhoneMethod::Observe, Some("sim-1"), json!({}));
    assert_eq!(
        code(&serve_remote_phone_call(&engine, &off, Some(&fence), &caller(), r.clone()).await),
        "skill_disabled"
    );
    for bad in ["", "a:b", "thr/../x", &"t".repeat(129)] {
        let odd = RemotePhoneCaller {
            node_id: "node-a".into(),
            thread_id: ThreadId::new(bad),
        };
        assert_eq!(
            code(&serve_remote_phone_call(&engine, &owner(), Some(&fence), &odd, r.clone()).await),
            "remote_phone_bad_caller",
            "{bad}"
        );
    }
    assert!(engine.calls.lock().unwrap().is_empty());
}

// ------------------------------------------------------------------ a real screen cell

#[tokio::test]
async fn a_screen_cell_drives_another_machines_phone_through_the_guest() {
    use crate::screen::child::CellRequest;
    use crate::screen::supervisor::Supervisor;
    // This host has no phones of its own: the cell's readiness gate must not block a remote bind.
    let transport = FakeTransport::ok();
    let engine: Arc<dyn PhoneEngine> = Arc::new(router(None, Some(transport.clone())));
    let supervisor = Supervisor::new(crate::screen::test_support::ensure_helper())
        .with_phone_engine(Some(engine));
    let code = r#"
        let refused = null;
        try { await screen.phone({ host: 5 }); } catch (e) { refused = e.code; }
        const phone = await screen.phone({ host: ' mac-b ' });
        const obs = await phone.observe({ screenshot: true });
        await phone.claimControl();
        await phone.tap({ x: 5, y: 6 });
        return { refused, device: phone.deviceId, host: obs.host };
    "#;
    let request = CellRequest {
        run_id: "run-1",
        turn_id: "turn-r",
        cell_id: "cell-r",
        code,
        reset: false,
        limits: json!({}),
        wall_ms: 30_000,
        mode: crate::screen::goat_port::CellMode::Screen,
        code_ctx: None,
        binding_hints: crate::screen::ScreenBindingHints::empty(),
        upload_roots: &[],
        brain_deadline: None,
    };
    let result = supervisor
        .run(supervisor.admit("thr_cell").unwrap(), request)
        .await
        .unwrap();
    assert_eq!(result.frame["status"], "completed", "{}", result.frame);
    assert_eq!(
        result.frame["value"],
        json!({"refused": "invalid_argument", "device": "sim-b", "host": "mac-b"}),
        "{}",
        result.frame
    );
    let sent = transport.sent.lock().unwrap();
    assert_eq!(
        sent.iter().map(|s| s.2.method).collect::<Vec<_>>(),
        vec![
            RemotePhoneMethod::Bind,
            RemotePhoneMethod::Observe,
            RemotePhoneMethod::ClaimControl,
            RemotePhoneMethod::Tap
        ]
    );
    assert!(
        sent.iter()
            .all(|s| s.0 == "mac-b" && s.1.as_str() == "thr_cell")
    );
    assert_eq!(
        sent[3].2.args,
        json!({"x": 5, "y": 6}).as_object().cloned().unwrap()
    );
}

#[tokio::test]
async fn input_needs_the_callers_own_lease_and_answers_never_leak_anothers() {
    let engine = FakeEngine::default();
    // A thread on the owner holds the phone under epoch 5.
    *engine.lease.lock().unwrap() = Some(PhoneControlLease {
        owner: Some("screen-cell:thr_local".into()),
        control_epoch: 5,
    });
    let control = Some(LiveAccessMode::Control);
    for (epoch, method, args) in [
        (Some(5), RemotePhoneMethod::Tap, json!({"ref": "@e1"})),
        (
            Some(9),
            RemotePhoneMethod::Type,
            json!({"ref": "@e1", "text": "x"}),
        ),
        (None, RemotePhoneMethod::Tap, json!({"x": 1, "y": 1})),
        (
            Some(5),
            RemotePhoneMethod::OpenApp,
            json!({"bundleId": "com.apple.Preferences"}),
        ),
    ] {
        let mut r = req(method, Some("sim-1"), args);
        r.control_epoch = epoch;
        let out = serve(&engine, control, r).await;
        assert_eq!(code(&out), "control_not_held", "{method:?} {epoch:?}");
        assert!(matches!(
            out,
            RemotePhoneOutcome::Refused {
                effect: RemotePhoneEffect::NotSent,
                ..
            }
        ));
    }
    assert!(
        engine.calls.lock().unwrap().is_empty(),
        "nothing reached the driver"
    );

    // A bind (view level) does not disclose the other holder's owner or epoch.
    let bound = serve(
        &engine,
        control,
        req(RemotePhoneMethod::Bind, None, json!({"deviceId": "sim-1"})),
    )
    .await;
    match &bound {
        RemotePhoneOutcome::Ok { value, .. } => {
            assert!(value["control"].get("owner").is_none(), "{value}");
            assert!(value["control"].get("controlEpoch").is_none(), "{value}");
            assert_eq!(value["control"]["allowControl"], true);
        }
        other => panic!("{other:?}"),
    }

    // Once this caller claims, its input runs under its own lease's epoch, not the one it sent.
    let claim = req(RemotePhoneMethod::ClaimControl, Some("sim-1"), json!({}));
    assert_eq!(code(&serve(&engine, control, claim).await), "ok");
    let mut tap = req(
        RemotePhoneMethod::Tap,
        Some("sim-1"),
        json!({"x": 1, "y": 1}),
    );
    tap.control_epoch = Some(5);
    assert_eq!(code(&serve(&engine, control, tap).await), "ok");
    let calls = engine.calls.lock().unwrap();
    assert_eq!(
        calls.last().unwrap().2.as_ref().unwrap().control_epoch,
        Some(7)
    );
}

/// An owner from before skipUnchanged refuses the call for naming it: the wish is dropped and the
/// call sent once more. Any other refusal is final.
#[tokio::test]
async fn an_older_owner_is_asked_again_without_skip_unchanged() {
    let refuse = |code: &str| RemotePhoneOutcome::Refused {
        code: code.into(),
        message: "no".into(),
        next_step: None,
        effect: RemotePhoneEffect::NotSent,
        raw_code: None,
        detail: None,
        recovery_action: None,
        retry_after_ms: None,
    };
    let old = ["includeMedia", "screenshot", "maxElements"];
    let transport = FakeTransport::answering(move |req| {
        if req.args.keys().any(|key| !old.contains(&key.as_str())) {
            return Ok(refuse("remote_phone_unknown_arg"));
        }
        Ok(RemotePhoneOutcome::Ok {
            value: json!({"ok": true, "imageRef": "img-9"}),
            effect: RemotePhoneEffect::NotSent,
            image: Some(RemotePhoneImage {
                image_ref: "img-9".into(),
                mime_type: "image/png".into(),
                data: "AQID".into(),
            }),
        })
    });
    let engine = router(None, Some(transport.clone()));
    let asked =
        json!({"screenshot": true, "skipUnchanged": true, "unchangedFromImageRef": "img-1"});
    let reply = engine
        .call(
            ctx(Some(remote_binding())),
            PhoneMethod::PhoneObserve,
            asked.clone(),
        )
        .await
        .expect("a picture");
    assert!(reply.image.is_some());
    {
        let sent = transport.sent.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(Value::Object(sent[0].2.args.clone()), asked);
        assert_eq!(
            Value::Object(sent[1].2.args.clone()),
            json!({"screenshot": true})
        );
    }
    // A batch names the wish inside its step.
    let old_batch = FakeTransport::answering(move |req| {
        if req.args["steps"][0]["args"].get("skipUnchanged").is_some() {
            return Ok(refuse("remote_phone_unknown_arg"));
        }
        Ok(RemotePhoneOutcome::Ok {
            value: json!({"ok": true}),
            effect: RemotePhoneEffect::NotSent,
            image: None,
        })
    });
    router(None, Some(old_batch.clone()))
        .call(
            ctx(Some(remote_binding())),
            PhoneMethod::PhoneBatch,
            json!({"steps": [{"method": "observe", "args": asked.clone()}]}),
        )
        .await
        .expect("a batch");
    assert_eq!(
        Value::Object(old_batch.sent.lock().unwrap()[1].2.args.clone()),
        json!({"steps": [{"method": "observe", "args": {"screenshot": true}}]})
    );

    let transport = FakeTransport::answering(move |_| Ok(refuse("live_access_off")));
    let engine = router(None, Some(transport.clone()));
    let error = engine
        .call(
            ctx(Some(remote_binding())),
            PhoneMethod::PhoneObserve,
            asked,
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "live_access_off");
    assert_eq!(transport.sent.lock().unwrap().len(), 1);
}

/// A simulator runs without the fence and shares this computer's network.
#[tokio::test]
async fn an_agent_behind_the_vault_fence_uses_no_phone_here_or_elsewhere() {
    use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};
    let local = Arc::new(FakeEngine::default());
    let transport = FakeTransport::ok();
    let engine = router(Some(local.clone()), Some(transport.clone()));
    let _seen = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let calls = [
        (None, PhoneMethod::PhoneBind, json!({"deviceId": "auto"})),
        (
            None,
            PhoneMethod::PhoneBind,
            json!({"deviceId": "auto", "host": "mac-b"}),
        ),
        (
            Some(remote_binding()),
            PhoneMethod::PhoneTap,
            json!({"x": 1, "y": 2}),
        ),
    ];
    for (binding, method, args) in calls {
        let mut fenced = ctx(binding.clone());
        fenced.thread = ThreadId::new("fenced");
        let error = engine.call(fenced, method, args.clone()).await.unwrap_err();
        assert_eq!(error.code(), "vault_fence");
        assert!(error.nothing_sent());
        assert!(
            local.calls.lock().unwrap().is_empty() && transport.sent.lock().unwrap().is_empty()
        );
        engine.call(ctx(binding), method, args).await.unwrap();
        local.calls.lock().unwrap().clear();
        transport.sent.lock().unwrap().clear();
    }
}
