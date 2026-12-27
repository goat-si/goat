use super::*;

/// Deterministic noisy RGB PNG (poorly compressible, like a dense phone screen) for budget tests.
fn noisy_png(width: u32, height: u32) -> Vec<u8> {
    let mut state: u32 = 0x2545_F491;
    let img = image::RgbImage::from_fn(width, height, |x, y| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = (state >> 24) as u8;
        image::Rgb([
            noise,
            ((x * 255) / width.max(1)) as u8 ^ (noise >> 2),
            ((y * 255) / height.max(1)) as u8,
        ])
    });
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn wrapped_reply_len(value: &Value) -> usize {
    serde_json::to_vec(&json!({"result": {"v": value}}))
        .unwrap()
        .len()
}

#[test]
fn phone_result_wrapper_bytes_matches_the_cell_reply_wrapper() {
    let value = json!({"elements": [{"role": "link"}], "locked": false});
    assert_eq!(
        wrapped_reply_len(&value),
        serde_json::to_vec(&value).unwrap().len() + PHONE_RESULT_WRAPPER_BYTES
    );
}

/// AND-14: a dense observe reply is cut to fit the cell's return limit as the cell wraps it, with
/// accurate counts, and the lock/secure flags survive the cut.
#[cfg(unix)]
#[tokio::test]
async fn and14_dense_observe_elements_fit_the_cell_return_limit() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    const TOTAL: usize = 400;
    let elements: Vec<Value> = (0..TOTAL)
        .map(|i| {
            json!({
                "elementRef": { "snapshotId": "snap-dense", "refId": format!("@e{i}") },
                "role": "link",
                "label": format!("Dense web view link number {i} with a long accessible name that a mobile page repeats"),
                "value": null,
                "bounds": { "x": 12.5, "y": 40.0 + i as f64, "width": 320.0, "height": 44.0 },
                "enabled": true,
                "isSecure": false
            })
        })
        .collect();
    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("and14.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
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
            let resp = match req["method"].as_str().unwrap_or("") {
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap-dense",
                        "nothingSent": false,
                        "detail": {
                            "snapshotId": "snap-dense",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "elements": elements.clone()
                        }
                    }
                }),
                "clear_taint" => json!({ "id": id, "ok": true, "result": { "cleared": true } }),
                other => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": other }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let ctx = |return_bytes: u32| PhoneCallCtx {
        thread: ThreadId::new("t-and14"),
        run_id: RunId::new("run-and14"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: "emulator-5554".to_owned(),
            control_epoch: None,
            host: None,
        }),
        target_ref: Some(json!({
            "kind": "phone", "environmentId": "t-and14", "runId": "run-and14",
            "turnId": "turn-1", "id": "phone_and14", "generation": 1
        })),
        limits: AppLimits {
            return_bytes,
            ..AppLimits::default()
        },
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };
    let default_return = AppLimits::default().return_bytes;

    // 1. Dense list, no maxElements: cut by bytes so the wrapped reply fits 64 KiB.
    let reply = engine
        .call(ctx(default_return), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("dense observe succeeds");
    let returned = reply.value["elements"].as_array().unwrap().len();
    assert!(
        wrapped_reply_len(&reply.value) <= default_return as usize,
        "wrapped reply {} bytes exceeds {default_return}",
        wrapped_reply_len(&reply.value)
    );
    assert!(returned > 100 && returned < TOTAL, "returned {returned}");
    assert_eq!(reply.value["elementsTruncated"], json!(true));
    assert_eq!(reply.value["returnedElements"], json!(returned));
    assert_eq!(reply.value["totalElements"], json!(TOTAL));
    assert_eq!(reply.value["locked"], json!(false));
    assert_eq!(reply.value["secureScreenDetected"], json!(false));
    assert_eq!(reply.value["privacyCurtainActive"], json!(false));
    assert!(reply.value.get("targetRef").is_some());

    // 2. maxElements cuts by count first; counts stay accurate.
    let reply = engine
        .call(
            ctx(default_return),
            PhoneMethod::PhoneObserve,
            json!({ "maxElements": 5 }),
        )
        .await
        .expect("observe with maxElements succeeds");
    assert_eq!(reply.value["elements"].as_array().unwrap().len(), 5);
    assert_eq!(reply.value["returnedElements"], json!(5));
    assert_eq!(reply.value["totalElements"], json!(TOTAL));
    assert_eq!(reply.value["elementsTruncated"], json!(true));

    // 3. A budget that holds everything keeps every element and says nothing was cut.
    let reply = engine
        .call(ctx(1_000_000), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe with a large budget succeeds");
    assert_eq!(reply.value["elements"].as_array().unwrap().len(), TOTAL);
    assert_eq!(reply.value["returnedElements"], json!(TOTAL));
    assert_eq!(reply.value["totalElements"], json!(TOTAL));
    assert_eq!(reply.value["elementsTruncated"], json!(false));

    // 4. A budget too small for even zero elements leaves the flags intact and the reply over the
    // limit, so the cell refuses it with reply_too_large.
    let reply = engine
        .call(ctx(200), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe returns the reply for the cell to refuse");
    assert_eq!(reply.value["returnedElements"], json!(0));
    assert_eq!(reply.value["elementsTruncated"], json!(true));
    assert_eq!(reply.value["locked"], json!(false));
    assert!(wrapped_reply_len(&reply.value) > 200);
    server.abort();
}

/// Test engine for the cell's image budget: binds one phone and answers observe with a real
/// screenshot through the production attach step, recording the image budget it was given.
struct ShotEngine {
    png_b64: String,
    seen_image_budgets: std::sync::Mutex<Vec<u32>>,
}

#[async_trait::async_trait]
impl PhoneEngine for ShotEngine {
    async fn readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
        PhoneReadiness::Ready
    }

    async fn call(
        &self,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        _args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        match method {
            PhoneMethod::PhoneBind => Ok(PhoneReply {
                value: json!({
                    "deviceId": "shot-1",
                    "binding": { "deviceId": "shot-1", "controlEpoch": null }
                }),
                effect: Effect::NotSent,
                image: None,
            }),
            PhoneMethod::PhoneObserve => {
                self.seen_image_budgets
                    .lock()
                    .unwrap()
                    .push(ctx.limits.image_bytes);
                let mut reply = PhoneReply {
                    value: json!({
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "elements": [],
                        "screenshotBase64": self.png_b64
                    }),
                    effect: Effect::NotSent,
                    image: None,
                };
                let clear = goat2_phone::CurtainSnapshot {
                    active: false,
                    epoch: goat2_phone::CurtainEpoch::default(),
                };
                super::observe_image::attach_observe_image(
                    &mut reply,
                    true,
                    clear,
                    clear,
                    ctx.limits.image_bytes,
                )?;
                Ok(reply)
            }
            _ => Err(PhoneError::new(
                "unsupported",
                "Not used by this test.",
                Effect::NotSent,
            )),
        }
    }

    async fn emergency_stop_all(&self) -> Value {
        json!({})
    }
}

/// AND-17: two screenshots in one cell. The engine is given what is left of the cell's image
/// budget, so the second screenshot is re-encoded to fit; when nothing can fit, the error says
/// how many bytes this cell has left and to take the next screenshot in a new cell.
#[tokio::test]
async fn and17_second_screenshot_in_one_cell_fits_the_remaining_image_budget() {
    use base64::Engine as _;
    let png = noisy_png(256, 256);
    let engine = Arc::new(ShotEngine {
        png_b64: base64::engine::general_purpose::STANDARD.encode(&png),
        seen_image_budgets: std::sync::Mutex::new(Vec::new()),
    });
    let supervisor =
        Supervisor::new(helper()).with_phone_engine(Some(engine.clone() as Arc<dyn PhoneEngine>));
    let code = r#"
        const phone = await screen.phone();
        const a = await phone.observe({ screenshot: true });
        let b;
        try {
            const r = await phone.observe({ screenshot: true });
            b = { ok: true, imageIncluded: r.imageIncluded, mimeType: r.mimeType,
                  hasRef: typeof r.imageRef === 'string' };
        } catch (e) {
            b = { ok: false, code: e.code, nextStep: e.nextStep, limit: e.limit };
        }
        return { a: [a.imageIncluded, a.mimeType], b };
    "#;

    // 1. Room for a smaller copy: the second screenshot arrives re-encoded as JPEG.
    let room = 60_000usize;
    let limit = png.len() + room;
    let fits = run_cell(
        &supervisor,
        "t-and17-fit",
        "turn-1",
        "cell-and17-fit",
        code,
        json!({ "imageBytes": limit }),
    )
    .await;
    assert_eq!(fits.frame["status"], "completed", "{}", fits.frame);
    assert_eq!(
        fits.frame["value"],
        json!({
            "a": [true, "image/png"],
            "b": { "ok": true, "imageIncluded": true, "mimeType": "image/jpeg", "hasRef": true }
        }),
        "{}",
        fits.frame
    );
    assert_eq!(
        *engine.seen_image_budgets.lock().unwrap(),
        vec![limit as u32, room as u32]
    );

    // 2. No room for any copy: image_too_large that names the bytes left and the next step.
    engine.seen_image_budgets.lock().unwrap().clear();
    let tight = png.len() + 100;
    let refused = run_cell(
        &supervisor,
        "t-and17-full",
        "turn-1",
        "cell-and17-full",
        code,
        json!({ "imageBytes": tight }),
    )
    .await;
    assert_eq!(refused.frame["status"], "completed", "{}", refused.frame);
    let b = &refused.frame["value"]["b"];
    assert_eq!(b["ok"], json!(false), "{}", refused.frame);
    assert_eq!(b["code"], json!("image_too_large"), "{}", refused.frame);
    assert!(
        b["nextStep"]
            .as_str()
            .is_some_and(|s| s.contains("new cell")),
        "{}",
        refused.frame
    );
    assert_eq!(
        b["limit"]["imageBytesRemaining"],
        json!(100),
        "{}",
        refused.frame
    );
    assert_eq!(b["limit"]["imageBytes"], json!(tight), "{}", refused.frame);
}

/// AND-17: an oversized screenshot is re-encoded under the limit only after every privacy check
/// passes; a withheld screenshot is never decoded or re-encoded, and nothing over the limit is
/// ever attached.
#[test]
fn and17_oversized_screenshot_reencodes_only_after_privacy_checks() {
    use base64::Engine as _;
    use goat2_phone::CurtainSnapshot;
    let png = noisy_png(256, 256);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    let clear = CurtainSnapshot {
        active: false,
        epoch: goat2_phone::CurtainEpoch::default(),
    };
    let reply_with = |locked: bool, secure_element: bool| PhoneReply {
        value: json!({
            "locked": locked,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "elements": [{
                "elementRef": { "snapshotId": "s", "refId": "@e1" },
                "role": "text_field",
                "label": "Field",
                "value": null,
                "bounds": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 },
                "enabled": true,
                "isSecure": secure_element
            }],
            "screenshotBase64": b64
        }),
        effect: Effect::NotSent,
        image: None,
    };

    // 1. Re-encoded under the limit with a matching mime type and imageRef.
    let limit = (png.len() / 2) as u32;
    let mut reply = reply_with(false, false);
    super::observe_image::attach_observe_image(&mut reply, true, clear, clear, limit)
        .expect("re-encoded screenshot fits");
    let image = reply.image.as_ref().expect("image attached");
    assert!(
        image.bytes.len() <= limit as usize,
        "{} > {limit}",
        image.bytes.len()
    );
    assert_eq!(image.mime_type, "image/jpeg");
    assert!(image.bytes.starts_with(&[0xFF, 0xD8]));
    assert!(image.well_formed());
    assert_eq!(reply.value["mimeType"], json!("image/jpeg"));
    assert_eq!(reply.value["imageRef"], json!(image.image_ref));
    assert_eq!(reply.value["imageIncluded"], json!(true));
    assert_eq!(reply.value["imageReencoded"], json!(true));
    assert!(reply.value.get("screenshotBase64").is_none());

    // 2. A limit no copy can meet is refused with the new-cell hint, never attached.
    let mut reply = reply_with(false, false);
    let err = super::observe_image::attach_observe_image(&mut reply, true, clear, clear, 100)
        .expect_err("nothing fits in 100 bytes");
    assert_eq!(err.code(), "image_too_large");
    assert!(err.next_step().is_some_and(|s| s.contains("new cell")));
    assert!(reply.image.is_none());

    // 3. Privacy first: a locked screen, a secure element or an active curtain withholds pixels
    // without an error, even when the screenshot is far over the limit.
    for (locked, secure, before) in [
        (true, false, clear),
        (false, true, clear),
        (
            false,
            false,
            CurtainSnapshot {
                active: true,
                epoch: goat2_phone::CurtainEpoch {
                    device_epoch: 1,
                    ..Default::default()
                },
            },
        ),
    ] {
        let mut reply = reply_with(locked, secure);
        super::observe_image::attach_observe_image(&mut reply, true, before, clear, 100)
            .expect("withheld screenshot is not an error");
        assert!(reply.image.is_none());
        assert_eq!(reply.value["imageIncluded"], json!(false));
        assert!(reply.value.get("imageRef").is_none());
        assert!(reply.value.get("imageReencoded").is_none());
        assert!(reply.value.get("screenshotBase64").is_none());
    }
}

/// A coordinate tap holds the touch down for a real dwell before lifting (a zero-length touch is
/// dropped by iOS HID as a no-op), and reports the input as delivered without claiming a screen
/// change it never checked.
#[tokio::test]
async fn coordinate_tap_dwells_between_touch_begin_and_end_and_is_not_screen_confirmed() {
    let driver = Arc::new(goat2_phone::MockPhoneDriver::new("sim-tap"));
    driver.set_locked(false);
    // Input is refused until an observation names the app on the screen.
    driver.set_foreground_bundle(Some("com.example.notes".to_owned()));
    let adapter = Arc::new(Goat2PhoneAdapter::with_mock(Arc::clone(&driver)));
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));
    let result = run_cell(
        &supervisor,
        "t-tap",
        "turn-1",
        "cell-1",
        r#"
            const phone = await screen.phone('sim-tap');
            await phone.claimControl();
            await phone.observe();
            const tap = await phone.tap({ x: 120, y: 240 });
            return { verdict: tap.verdict, screenVerified: tap.screenVerified };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(result.frame["status"], "completed", "{}", result.frame);
    let instants = driver.live_input_instants();
    assert_eq!(instants.len(), 2, "touch begin + touch end");
    let held = instants[1].duration_since(instants[0]);
    assert!(
        held >= super::engine::PHONE_TAP_DWELL,
        "touch was held only {held:?}; it must be held at least {:?}",
        super::engine::PHONE_TAP_DWELL
    );
    assert_eq!(
        result.frame["value"],
        json!({ "verdict": "delivered", "screenVerified": false }),
        "{}",
        result.frame
    );
    let sent = driver.live_input_events();
    assert_eq!(sent.len(), 2);
    assert!(matches!(
        sent[0],
        goat2_phone::LiveInputEvent::TouchBegin { contact_id: 1, .. }
    ));
    assert!(matches!(
        sent[1],
        goat2_phone::LiveInputEvent::TouchEnd { contact_id: 1, .. }
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn open_app_launch_rejected_surfaces_static_refusal_without_leaking_or_tainting() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("open-app-launch-rejected.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "act" => json!({
                    "id": id,
                    "ok": false,
                    "error": {
                        "code": "launch_rejected",
                        "message": "INTERNAL_RAW_BUNDLE_TRACE_DO_NOT_ECHO"
                    }
                }),
                _ => json!({ "id": id, "ok": true, "result": {} }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine =
        Goat2PhoneEngine::with_access_policy(Arc::clone(&adapter), Arc::new(AllowAllPhonePolicy));
    let ctx = PhoneCallCtx {
        thread: ThreadId::new("t-launch-rej"),
        run_id: RunId::new("run-launch-rej"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: "sim-launch-rej".to_owned(),
            control_epoch: Some(4),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };
    let err = engine
        .call(
            ctx,
            PhoneMethod::PhoneOpenApp,
            json!({ "bundleId": "com.nonexistent.test" }),
        )
        .await
        .expect_err("launch_rejected must refuse");
    assert_eq!(err.code, "launch_rejected");
    assert_eq!(err.effect, Effect::NotSent);
    assert!(
        !err.message.contains("INTERNAL_RAW_BUNDLE_TRACE"),
        "raw sidecar message must not leak into PhoneError.message: {}",
        err.message
    );
    assert!(
        !adapter.is_tainted("sim-launch-rej").await.unwrap_or(true),
        "launch_rejected must not taint session"
    );

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn open_app_launch_rejected_surfaces_allowlisted_apple_domain_and_code_without_leaking_paths()
{
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("open-app-launch-rejected-domain.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let resp = json!({
                "id": id,
                "ok": false,
                "error": {
                    "code": "launch_rejected",
                    "message": "bundle_not_launchable: Error Domain=FBSOpenApplicationServiceErrorDomain Code=4 UserInfo={NSLocalizedDescription=/Users/private/secret.app}"
                }
            });
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine =
        Goat2PhoneEngine::with_access_policy(Arc::clone(&adapter), Arc::new(AllowAllPhonePolicy));
    let ctx = PhoneCallCtx {
        thread: ThreadId::new("t-launch-rej-domain"),
        run_id: RunId::new("run-launch-rej-domain"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: "sim-launch-rej-domain".to_owned(),
            control_epoch: Some(4),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };
    let err = engine
        .call(
            ctx,
            PhoneMethod::PhoneOpenApp,
            json!({ "bundleId": "com.nonexistent.test" }),
        )
        .await
        .expect_err("launch_rejected must refuse");
    assert_eq!(err.code, "launch_rejected");
    assert_eq!(err.effect, Effect::NotSent);
    assert!(
        err.message
            .contains("bundle_not_launchable (FBSOpenApplicationServiceErrorDomain, code=4)"),
        "expected allowlisted Apple domain and code in PhoneError.message, got: {}",
        err.message
    );
    assert!(
        !err.message.contains("/Users/private") && !err.message.contains("NSLocalizedDescription"),
        "raw paths/UserInfo must never leak into PhoneError.message: {}",
        err.message
    );
    assert!(
        !adapter
            .is_tainted("sim-launch-rej-domain")
            .await
            .unwrap_or(true),
        "launch_rejected with allowlisted domain must not taint session"
    );

    server.abort();
}
