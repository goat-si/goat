//! phone.fillSecret with a target: the cell sends the field's ref and snapshot, and the sidecar's
//! secure-target refusals reach the cell as their own codes with nothing sent.

use std::sync::{Arc, Mutex};

use goat2_contracts::ThreadId;
use goat2_phone::Goat2PhoneAdapter;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use super::*;
use crate::screen::child::CellRequest;
use crate::screen::supervisor::Supervisor;

const DEVICE: &str = "sim-fill-target";

/// Binds one phone, answers observe with one secure field and records every fill call.
struct RecordingEngine {
    fills: Mutex<Vec<Value>>,
}

#[async_trait::async_trait]
impl PhoneEngine for RecordingEngine {
    async fn readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
        PhoneReadiness::Ready
    }

    async fn call(
        &self,
        _ctx: PhoneCallCtx,
        method: PhoneMethod,
        mut args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        let value = match method {
            PhoneMethod::PhoneBind => json!({
                "deviceId": DEVICE,
                "binding": { "deviceId": DEVICE, "controlEpoch": null }
            }),
            PhoneMethod::PhoneObserve => json!({
                "snapshotId": "snap-1",
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "elements": [
                    { "elementRef": { "snapshotId": "snap-1", "refId": "@e1" }, "role": "text_field", "label": "Email" },
                    { "elementRef": { "snapshotId": "snap-1", "refId": "@e2" }, "role": "secure_text_field", "label": "Password", "isSecure": true }
                ]
            }),
            PhoneMethod::PhoneFillSecret => {
                if let Some(map) = args.as_object_mut() {
                    map.remove("targetRef");
                }
                self.fills.lock().unwrap().push(args);
                json!({ "method": "phone.fillSecret", "verdict": "confirmed" })
            }
            _ => {
                return Err(PhoneError::new(
                    "unsupported",
                    "Not used by this test.",
                    Effect::NotSent,
                ));
            }
        };
        Ok(PhoneReply {
            value,
            effect: if method == PhoneMethod::PhoneFillSecret {
                Effect::Started
            } else {
                Effect::NotSent
            },
            image: None,
        })
    }

    async fn emergency_stop_all(&self) -> Value {
        json!({})
    }
}

async fn run_cell(supervisor: &Supervisor, code: &str) -> Value {
    let request = CellRequest {
        run_id: "run-1",
        turn_id: "turn-1",
        cell_id: "cell-fill-target",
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
    supervisor
        .run(supervisor.admit("t-fill-target").unwrap(), request)
        .await
        .unwrap()
        .frame
}

#[tokio::test]
async fn fill_secret_sends_the_target_ref_and_snapshot_and_keeps_the_targetless_form() {
    let engine = Arc::new(RecordingEngine {
        fills: Mutex::new(Vec::new()),
    });
    let supervisor = Supervisor::new(crate::screen::test_support::ensure_helper())
        .with_phone_engine(Some(engine.clone() as Arc<dyn PhoneEngine>));
    let frame = run_cell(
        &supervisor,
        r#"
            const phone = await screen.phone();
            const obs = await phone.observe();
            await phone.fillSecret('secret-ref:0123456789abcdef0123456789abcdef', 'text', obs.ref(2));
            await phone.fillSecret('iphone.passcode', 'text', '@e2');
            await phone.fillSecret('iphone.passcode', 'ax_press', { refId: '@e1' });
            await phone.fillSecret('iphone.passcode', 'text', obs.elements[1].elementRef);
            await phone.fillSecret('iphone.passcode');
            const bad = [];
            for (const call of [
                () => phone.fillSecret('iphone.passcode', 'text', { x: 10, y: 20 }),
                () => phone.fillSecret('iphone.passcode', 'text', 'e2'),
                () => phone.fillSecret('iphone.passcode', 'text', { ...obs.ref(2) }),
                () => phone.fillSecret('iphone.passcode', 'text', '@e2', {}),
                () => phone.fillSecret('iphone.passcode', '@e2'),
            ]) {
                try { await call(); bad.push('accepted'); }
                catch (e) { bad.push(e.code + ':' + e.nothingSent); }
            }
            return bad;
        "#,
    )
    .await;
    assert_eq!(frame["status"], "completed", "{frame}");
    assert_eq!(
        frame["value"],
        json!([
            "invalid_argument:true",
            "invalid_argument:true",
            "stale_reference:true",
            "invalid_argument:true",
            "invalid_argument:true",
        ]),
        "{frame}"
    );
    assert_eq!(
        *engine.fills.lock().unwrap(),
        vec![
            json!({ "handle": "secret-ref:0123456789abcdef0123456789abcdef", "mode": "text", "refId": "@e2", "snapshotId": "snap-1" }),
            json!({ "handle": "iphone.passcode", "mode": "text", "refId": "@e2", "snapshotId": "snap-1" }),
            json!({ "handle": "iphone.passcode", "mode": "ax_press", "refId": "@e1", "snapshotId": "snap-1" }),
            json!({ "handle": "iphone.passcode", "mode": "text", "refId": "@e2", "snapshotId": "snap-1" }),
            // No mode given: the host picks it.
            json!({ "handle": "iphone.passcode", "snapshotId": "snap-1" }),
        ]
    );
}

/// Fake sidecar: observe shows a login screen; every act answers the UDS error code.
fn spawn_refusing_sidecar(
    sock: &std::path::Path,
    code: &'static str,
) -> (tokio::task::JoinHandle<()>, Arc<Mutex<Vec<Value>>>) {
    let listener = UnixListener::bind(sock).unwrap();
    let acts = Arc::new(Mutex::new(Vec::new()));
    let acts_in_task = Arc::clone(&acts);
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .unwrap_or(0)
                == 0
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let out = match req["method"].as_str().unwrap_or("") {
                "observe" => json!({ "id": id, "ok": true, "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap-login",
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {
                        "method": "phone.observe",
                        "deviceId": DEVICE,
                        "snapshotId": "snap-login",
                        "foregroundBundle": "com.example.login",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "elements": []
                    }
                }}),
                "act" => {
                    acts_in_task
                        .lock()
                        .unwrap()
                        .push(req["params"]["command"].clone());
                    json!({ "id": id, "ok": false, "error": { "code": code, "message": "refused" } })
                }
                _ => json!({ "id": id, "ok": true, "result": {} }),
            };
            let mut out = out.to_string();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });
    (task, acts)
}

fn ctx(call_id: u64) -> PhoneCallCtx {
    PhoneCallCtx {
        thread: ThreadId::new("t-fill-target"),
        run_id: RunId::new("run-fill-target"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id,
        binding: Some(PhoneBinding {
            device_id: DEVICE.to_owned(),
            control_epoch: Some(3),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(30),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    }
}

#[tokio::test]
async fn sidecar_secure_target_refusals_reach_the_cell_as_their_own_codes() {
    for (sidecar_code, cell_code) in [
        ("secure_target_required", "secure_target_required"),
        ("target_not_secure_field", "target_not_secure_field"),
        ("keypad_target_required", "keypad_target_required"),
        ("no_secure_target_detected", "no_secure_target_detected"),
        ("STALE_OBSERVATION", "stale_reference"),
        ("secret_scope_mismatch", "secret_scope_mismatch"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("fill-target.sock");
        let (server, acts) = spawn_refusing_sidecar(&sock, sidecar_code);
        let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
        let engine = Goat2PhoneEngine::with_access_policy(
            Arc::clone(&adapter),
            Arc::new(AllowAllPhonePolicy),
        );
        engine
            .call(ctx(1), PhoneMethod::PhoneObserve, json!({}))
            .await
            .expect("observe succeeds");
        let err = engine
            .call(
                ctx(2),
                PhoneMethod::PhoneFillSecret,
                json!({ "handle": "iphone.passcode", "mode": "text", "refId": "@e2" }),
            )
            .await
            .expect_err("the sidecar refuses the fill");
        assert_eq!(err.code, cell_code, "{sidecar_code}: {err:?}");
        assert_eq!(err.effect, Effect::NotSent, "{sidecar_code}");
        if goat2_phone::secure_fill_refusal_code(sidecar_code).is_some() {
            let next = err.next_step.unwrap_or_default();
            assert!(next.contains("phone.fillSecret("), "{sidecar_code}: {next}");
        }
        assert!(
            !adapter.is_tainted(DEVICE).await.unwrap(),
            "{sidecar_code} must not taint the session"
        );
        let sent = acts.lock().unwrap().clone();
        assert_eq!(sent.len(), 1, "{sidecar_code}: {sent:?}");
        assert!(
            sent[0].to_string().contains("@e2"),
            "{sidecar_code}: the target ref reaches the sidecar: {}",
            sent[0]
        );
        server.abort();
    }
}

#[tokio::test]
async fn fill_secret_omitted_mode_defaults_to_text_for_ref_target_and_android_devices() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("fill-mode-default.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let platform = Arc::new(Mutex::new("physical_ios".to_owned()));
    let acts = Arc::new(Mutex::new(Vec::<Value>::new()));
    let (plat_t, acts_t) = (Arc::clone(&platform), Arc::clone(&acts));
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .unwrap_or(0)
                == 0
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let p = plat_t.lock().unwrap().clone();
            let out = match req["method"].as_str().unwrap_or("") {
                "observe" => json!({ "id": id, "ok": true, "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap-mode",
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {
                        "method": "phone.observe",
                        "deviceId": DEVICE,
                        "snapshotId": "snap-mode",
                        "platform": p,
                        "foregroundBundle": "com.example.login",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "elements": []
                    }
                }}),
                "act" => {
                    acts_t
                        .lock()
                        .unwrap()
                        .push(req["params"]["command"].clone());
                    json!({ "id": id, "ok": true, "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": null,
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": { "method": "phone.fillSecret" }
                    }})
                }
                _ => json!({ "id": id, "ok": true, "result": {} }),
            };
            let mut out = out.to_string();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
    let engine =
        Goat2PhoneEngine::with_access_policy(Arc::clone(&adapter), Arc::new(AllowAllPhonePolicy));

    // 1) iOS with omitted mode and NO refId -> stays keypad.
    engine
        .call(ctx(1), PhoneMethod::PhoneObserve, json!({}))
        .await
        .unwrap();
    engine
        .call(
            ctx(2),
            PhoneMethod::PhoneFillSecret,
            json!({ "handle": "iphone.passcode" }),
        )
        .await
        .unwrap();

    // 2) iOS with omitted mode and refId present -> defaults to text.
    engine
        .call(
            ctx(3),
            PhoneMethod::PhoneFillSecret,
            json!({ "handle": "iphone.passcode", "refId": "@e2" }),
        )
        .await
        .unwrap();

    // 3) Explicit keypad mode with refId -> respects explicit keypad.
    engine
        .call(
            ctx(4),
            PhoneMethod::PhoneFillSecret,
            json!({ "handle": "iphone.passcode", "mode": "keypad", "refId": "@e2" }),
        )
        .await
        .unwrap();

    // 4) Android with omitted mode and NO refId -> defaults to text (no Android keypad mode).
    *platform.lock().unwrap() = "physical_android".to_owned();
    engine
        .call(ctx(5), PhoneMethod::PhoneObserve, json!({}))
        .await
        .unwrap();
    engine
        .call(
            ctx(6),
            PhoneMethod::PhoneFillSecret,
            json!({ "handle": "android.password" }),
        )
        .await
        .unwrap();

    let sent = acts.lock().unwrap().clone();
    assert_eq!(sent.len(), 4, "{sent:?}");
    assert_eq!(sent[0]["mode"], json!("keypad"));
    assert_eq!(sent[1]["mode"], json!("text"));
    assert_eq!(sent[2]["mode"], json!("keypad"));
    assert_eq!(sent[3]["mode"], json!("text"));
    server.abort();
}
