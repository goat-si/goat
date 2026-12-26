use crate::HostMcp as _;
use std::sync::Arc;

use goat2_contracts::{
    HandoffLocation, HandoffTarget, HandoffTargetId, HandoffTargetKnown, HandoffTitle, LogEvent,
    ModelSelection, RequestHandoff, RequestId, RequestKind, RequestOpened, RequestOutcome,
    RequestSecretDelivery, RequestSecretInput, RunId, RuntimeMode, SecretRequestKindKnown,
    ThreadId, ThreadKind,
};

use crate::api::{Caller, ErrorCode, HandoffWithdrawArgs, McpHost, SurfaceResult};
use crate::core::commands::{NewThread, create_thread};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

fn test_host() -> (tempfile::TempDir, Host, ThreadId, Caller) {
    test_host_with_app(None)
}
fn test_host_with_app(
    app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
) -> (tempfile::TempDir, Host, ThreadId, Caller) {
    test_host_in_mode(app_engine, RuntimeMode::ApprovalRequired)
}

fn test_host_in_mode(
    app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
    runtime_mode: RuntimeMode,
) -> (tempfile::TempDir, Host, ThreadId, Caller) {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    opts.app_engine = app_engine;
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();
    let card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Secret handoff test".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    let run_id = RunId::new("run_handoff_1");
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        process_generation: 1,
        thread_id: card.id.clone(),
        run_id,
        kind: ThreadKind::User,
    };
    (dir, host, card.id, caller)
}

async fn screen_value(host: &Host, caller: &Caller, code: &str) -> serde_json::Value {
    let result = host
        .mcp()
        .screen_run(
            caller,
            serde_json::from_value(serde_json::json!({"code":code})).unwrap(),
            true,
        )
        .await;
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("screen call failed: {result:?}")
    };
    assert_eq!(value["status"], "completed", "{value}");
    value["value"].clone()
}

/// A completed cell's named screenshots reach the live result, else its latest one; they never
/// appear in the serialized (logged or JSON) form of the result.
#[tokio::test]
async fn screen_images_attach_when_named_or_as_the_latest_capture() {
    use crate::screen::app_port::{AppImage, AppMethod, Effect, fake::FakeApp};
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    let image = |r: &str| AppImage {
        image_ref: r.into(),
        mime_type: "image/png",
        bytes: vec![0x89, b'P', b'N', b'G', 7, 7, 7],
    };
    app.reply_with_image(
        AppMethod::ListApps,
        serde_json::json!({"imageRef": "shot-1", "width": 2}),
        image("shot-1"),
        Effect::NotSent,
    );
    app.reply_with_image(
        AppMethod::ListApps,
        serde_json::json!({"imageRef": "shot-2", "width": 2}),
        image("shot-2"),
        Effect::NotSent,
    );
    for shot in ["shot-3", "shot-4"] {
        app.reply_with_image(
            AppMethod::ListApps,
            serde_json::json!({"imageRef": shot, "width": 2}),
            image(shot),
            Effect::NotSent,
        );
    }
    let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
    let run = |code: &'static str| {
        let host = host.clone();
        let caller = caller.clone();
        async move {
            host.mcp()
                .screen_run(
                    &caller,
                    serde_json::from_value(serde_json::json!({ "code": code })).unwrap(),
                    true,
                )
                .await
        }
    };
    let returned = run("const r = await screen.list_apps(); return r").await;
    let SurfaceResult::Ok { value, images, .. } = &returned else {
        panic!("{returned:?}")
    };
    assert_eq!(value["status"], "completed", "{value}");
    assert_eq!(value["value"]["imageRef"], "shot-1");
    assert_eq!(images.len(), 1);
    assert_eq!(images[0], image("shot-1"));
    assert!(value.get("screenshotHint").is_none(), "{value}");
    let serialized = serde_json::to_string(&returned).unwrap();
    assert!(!serialized.contains("images"), "{serialized}");
    assert!(!serialized.contains("PNG"), "image bytes never serialize");

    let latest = run("await screen.list_apps(); return 'not returned'").await;
    let SurfaceResult::Ok { value, images, .. } = &latest else {
        panic!("{latest:?}")
    };
    assert_eq!(value["status"], "completed", "{value}");
    assert_eq!(
        images.as_slice(),
        [image("shot-2")],
        "the latest capture attaches"
    );
    assert!(value.get("screenshotHint").is_none(), "{value}");

    let partial =
        run("const a = await screen.list_apps(); await screen.list_apps(); return a").await;
    let SurfaceResult::Ok { value, images, .. } = &partial else {
        panic!("{partial:?}")
    };
    assert_eq!(
        images.as_slice(),
        [image("shot-3")],
        "a named capture wins over the latest"
    );
    assert!(
        value["screenshotHint"].as_str().is_some_and(|hint| {
            hint.contains("imageRef")
                && hint.contains("screen.emitImage(shot)")
                && hint.contains("app.screenshot()")
                && hint.contains("phone.observe({ screenshot: true })")
                && hint.contains("tab.observe({ screenshot: true })")
        }),
        "an omitted screenshot must include actionable screenshotHint for app/phone/tab: {value}"
    );
}

/// Regression test for #6581: when a cell takes multiple screenshots and drops unselected ones
/// (only-latest fallback, named subset, or incomplete cell), the cell result must explicitly
/// report the exact dropped count, dropped imageRefs, and actionable hint — never silent loss.
#[tokio::test]
async fn screen_cell_result_reports_exact_dropped_screenshot_count_and_refs() {
    use crate::screen::app_port::{AppImage, AppMethod, Effect, fake::FakeApp};
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    let image = |r: &str| AppImage {
        image_ref: r.into(),
        mime_type: "image/png",
        bytes: vec![0x89, b'P', b'N', b'G', 7, 7, 7],
    };
    for shot in ["s1", "s2", "s3", "s4", "s5", "s6", "s7"] {
        app.reply_with_image(
            AppMethod::ListApps,
            serde_json::json!({"imageRef": shot, "width": 2}),
            image(shot),
            Effect::NotSent,
        );
    }
    let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
    let run = |code: &'static str| {
        let host = host.clone();
        let caller = caller.clone();
        async move {
            host.mcp()
                .screen_run(
                    &caller,
                    serde_json::from_value(serde_json::json!({ "code": code })).unwrap(),
                    true,
                )
                .await
        }
    };

    // 1. Completed cell takes 3 screenshots without naming any -> latest (s3) kept, 2 dropped.
    let unnamed = run(
        "await screen.list_apps(); await screen.list_apps(); await screen.list_apps(); return 'done'",
    )
    .await;
    let SurfaceResult::Ok { value, images, .. } = &unnamed else {
        panic!("{unnamed:?}")
    };
    assert_eq!(images.as_slice(), [image("s3")]);
    assert_eq!(value["screenshotsDropped"], serde_json::json!(2), "{value}");
    assert_eq!(
        value["droppedImageRefs"],
        serde_json::json!(["s1", "s2"]),
        "{value}"
    );
    assert!(
        value["screenshotHint"]
            .as_str()
            .is_some_and(|h| h.contains("2 of 3") && h.contains("screen.emitImage")),
        "hint must state exact dropped count and emitImage guidance: {value}"
    );

    // 2. Completed cell emits both screenshots -> 0 dropped, no hint/dropped fields.
    let all_emitted = run(
        "const a = await screen.list_apps(); screen.emitImage(a); const b = await screen.list_apps(); screen.emitImage(b); return 'ok'",
    )
    .await;
    let SurfaceResult::Ok { value, images, .. } = &all_emitted else {
        panic!("{all_emitted:?}")
    };
    assert_eq!(images.as_slice(), [image("s4"), image("s5")]);
    assert!(value.get("screenshotsDropped").is_none(), "{value}");
    assert!(value.get("droppedImageRefs").is_none(), "{value}");
    assert!(value.get("screenshotHint").is_none(), "{value}");

    // 3. Failed cell took 2 screenshots -> both dropped and explicitly reported.
    let failed =
        run("await screen.list_apps(); await screen.list_apps(); throw new Error('boom')").await;
    let SurfaceResult::Ok { value, images, .. } = &failed else {
        panic!("{failed:?}")
    };
    assert_eq!(value["status"], "failed", "{value}");
    assert!(images.is_empty());
    assert_eq!(value["screenshotsDropped"], serde_json::json!(2), "{value}");
    assert_eq!(
        value["droppedImageRefs"],
        serde_json::json!(["s6", "s7"]),
        "{value}"
    );
    assert!(
        value["screenshotHint"]
            .as_str()
            .is_some_and(|h| h.contains("2 of 2") && h.contains("did not complete")),
        "incomplete cell dropping screenshots must report exact count and reason: {value}"
    );
}

fn png(width: u32, height: u32, tag: u8) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, tag]);
    bytes
}

#[test]
fn image_size_reads_png_and_jpeg_headers_only() {
    let size =
        |mime: &str, bytes: &[u8]| super::image_size(mime, bytes).map(|(w, h)| (w.get(), h.get()));
    assert_eq!(size("image/png", &png(640, 480, 0)), Some((640, 480)));
    assert_eq!(size("image/png", &png(0, 480, 0)), None, "zero width");
    assert_eq!(
        size("image/png", &png(640, 480, 0)[..20]),
        None,
        "truncated"
    );
    assert_eq!(size("image/jpeg", &png(640, 480, 0)), None, "type mismatch");
    // SOI, an APP0 segment, then SOF0 with height 300 and width 400.
    let jpeg = [
        0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC0, 0, 11, 8, 0x01, 0x2C, 0x01, 0x90, 3,
    ];
    assert_eq!(size("image/jpeg", &jpeg), Some((400, 300)));
    assert_eq!(size("image/jpeg", &jpeg[..10]), None, "truncated");
    assert_eq!(size("image/gif", &jpeg), None);
}

/// Thumbnails (decision 2026-11-30): a completed cell's row keeps refs to at most four of the
/// redacted screenshots it returned, stored in the thread's asset store; the log holds no
/// bytes, and a failed cell keeps none.
#[tokio::test]
async fn a_completed_cell_row_keeps_up_to_four_returned_thumbnails() {
    use crate::screen::app_port::{AppImage, AppMethod, Effect, fake::FakeApp};
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    for n in 0..6u8 {
        app.reply_with_image(
            AppMethod::ListApps,
            serde_json::json!({"imageRef": format!("shot-{n}")}),
            AppImage {
                image_ref: format!("shot-{n}"),
                mime_type: "image/png",
                bytes: png(32, 24, n),
            },
            Effect::NotSent,
        );
    }
    let (_dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
    let returned = host
            .mcp().screen_run(
                &caller,
                serde_json::from_value(serde_json::json!({"code":
                    "const out = []; for (let i = 0; i < 5; i++) out.push(await screen.list_apps()); return out"}))
                .unwrap(),
                true,
            )
            .await;
    let SurfaceResult::Ok { value, images, .. } = &returned else {
        panic!("{returned:?}")
    };
    assert_eq!(value["status"], "completed", "{value}");
    assert_eq!(
        images.len(),
        5,
        "the live result carries every returned image"
    );
    let failed = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(serde_json::json!({"code":
                    "const r = await screen.list_apps(); throw new Error(r.imageRef)"}))
            .unwrap(),
            true,
        )
        .await;
    assert!(matches!(failed, SurfaceResult::Ok { .. }), "{failed:?}");
    let rows: Vec<_> = host
        .store()
        .read_after(&thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::ItemCompleted(done) => match done.item.body {
                goat2_contracts::TurnItemBody::ScreenCell { images, .. } => Some(images),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 2, "one row per cell");
    let kept = &rows[0];
    assert_eq!(kept.len(), 4, "at most four thumbnails");
    for (n, image) in kept.iter().enumerate() {
        assert_eq!(
            (image.width.get(), image.height.get(), image.byte_len),
            (32, 24, png(32, 24, n as u8).len() as u64)
        );
        let (bytes, mime) = host
            .files_state()
            .assets()
            .read_thread_blob(&thread, &image.attachment_id)
            .unwrap();
        assert_eq!((bytes, mime.as_str()), (png(32, 24, n as u8), "image/png"));
    }
    assert!(rows[1].is_empty(), "a failed cell keeps no thumbnails");
}

/// G36: an app call refused while computer-use permission waits for the person answers
/// needs_human with the engine's request id; after a possible effect the failed result stays
/// and names the request; a decline stays an ordinary error.
#[tokio::test]
async fn a_pending_computer_use_permission_answers_needs_human() {
    use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    app.fail(
        AppMethod::ListApps,
        "computer_use_permission_pending",
        Effect::NotSent,
    );
    app.fail(
        AppMethod::ListApps,
        "computer_use_permission_pending",
        Effect::NotSent,
    );
    app.reply(
        AppMethod::BindApp,
        serde_json::json!({"pid":42,"windowId":7}),
        Effect::NotSent,
    );
    app.reply(
        AppMethod::Click,
        serde_json::json!({"clicked":true}),
        Effect::Started,
    );
    app.fail(
        AppMethod::ListApps,
        "computer_use_permission_pending",
        Effect::NotSent,
    );
    app.fail(
        AppMethod::ListApps,
        "computer_use_permission_declined",
        Effect::NotSent,
    );
    let (_dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
    let run = |code: &'static str| {
        let host = host.clone();
        let caller = caller.clone();
        async move {
            host.mcp()
                .screen_run(
                    &caller,
                    serde_json::from_value(serde_json::json!({ "code": code })).unwrap(),
                    true,
                )
                .await
        }
    };
    let request = crate::cua::desk::permission_request_id(&thread, &caller.run_id);
    let pending = run("return await screen.list_apps()").await;
    let SurfaceResult::NeedsHuman { handoff, next, .. } = &pending else {
        panic!("{pending:?}")
    };
    assert_eq!(handoff.handoff_id, request.to_string());
    assert_eq!(
        (handoff.kind.as_str(), handoff.state.as_str()),
        ("approval", "pending")
    );
    assert!(handoff.title.contains("end your turn"), "{}", handoff.title);
    assert_eq!(
        next.as_ref().map(|n| (n.after.as_str(), n.path.as_str())),
        Some(("approval", "screen.run"))
    );

    // A cell that catches the refusal and finishes keeps its value, naming the request.
    let caught = run(
        "try { await screen.list_apps(); return 'no' } catch (e) { return 'caught ' + e.code }",
    )
    .await;
    let SurfaceResult::Ok { value, .. } = &caught else {
        panic!("{caught:?}")
    };
    assert_eq!(
        value["value"], "caught computer_use_permission_pending",
        "{value}"
    );
    assert_eq!(value["permissionRequestId"], request.to_string(), "{value}");

    let after_click = run("const a = await screen.app({window_id:7}); await a.click({window:[3,4]}); return await screen.list_apps()").await;
    let SurfaceResult::Ok { value, .. } = &after_click else {
        panic!("{after_click:?}")
    };
    assert_eq!(value["status"], "failed", "{value}");
    assert_eq!(
        value["possiblyLandedCallIds"].as_array().map(Vec::len),
        Some(1),
        "{value}"
    );
    assert_eq!(value["permissionRequestId"], request.to_string(), "{value}");

    let declined = run("return await screen.list_apps()").await;
    let SurfaceResult::Ok { value, .. } = &declined else {
        panic!("{declined:?}")
    };
    assert_eq!(value["status"], "failed", "{value}");
    assert!(value.get("permissionRequestId").is_none(), "{value}");
}

/// G36 review P2: after a grant, a revoke and a re-ask in the same run the engine has
/// <base>_1 open, and needs_human names that attempt, not the closed base request.
#[tokio::test]
async fn needs_human_names_the_permission_attempt_that_is_open() {
    use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
    use goat2_contracts::{RequestKind, RequestOpened, RequestOrigin, RequestResolved};
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    app.fail(
        AppMethod::ListApps,
        "computer_use_permission_pending",
        Effect::NotSent,
    );
    let (_dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
    let base = crate::cua::desk::permission_request_id(&thread, &caller.run_id);
    let attempt = RequestId::new(format!("{base}_1"));
    let opened = |id: &RequestId| {
        LogEvent::RequestOpened(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: id.clone(),
            run_id: Some(caller.run_id.clone()),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Allow computer use".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        })
    };
    host.append(
        &thread,
        vec![
            opened(&base),
            LogEvent::RequestResolved(RequestResolved {
                request_id: base.clone(),
                outcome: goat2_contracts::RequestOutcome::Withdrawn,
                option_id: None,
                text: None,
                answers: None,
            }),
            opened(&attempt),
        ],
    )
    .unwrap();
    let pending = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(serde_json::json!({"code":"return await screen.list_apps()"}))
                .unwrap(),
            true,
        )
        .await;
    let SurfaceResult::NeedsHuman { handoff, .. } = &pending else {
        panic!("{pending:?}")
    };
    assert_eq!(handoff.handoff_id, attempt.to_string());
}

#[tokio::test]
async fn screen_host_binds_and_clicks_app() {
    use crate::screen::app_port::{AppBinding, AppMethod, Effect, fake::FakeApp};
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    app.reply(
        AppMethod::BindApp,
        serde_json::json!({"pid":42,"windowId":7}),
        Effect::NotSent,
    );
    app.reply(
        AppMethod::Click,
        serde_json::json!({"clicked":true}),
        Effect::Started,
    );
    let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
    let value = screen_value(&host, &caller, "screen.debug=true; const a=await screen.app({window_id:7}); const r=await a.click({window:[3,4]}); return ({windowId:a.windowId, result:r.result.debug.value})").await;
    assert_eq!(
        value,
        serde_json::json!({"windowId":7,"result":{"clicked":true}})
    );
    let calls = app.calls();
    assert_eq!(
        calls.iter().map(|c| c.method).collect::<Vec<_>>(),
        vec![AppMethod::BindApp, AppMethod::Click]
    );
    assert_eq!(
        calls[1].ctx.binding,
        Some(AppBinding {
            pid: 42,
            window_id: 7
        })
    );
    assert_eq!(
        calls[1].args,
        serde_json::json!({"x":3,"y":4,"coordinate_space":"window_points"})
    );
}

#[tokio::test]
async fn screen_host_refuses_call_past_cell_limit_without_sending() {
    use crate::screen::app_port::fake::FakeApp;
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
    let value = screen_value(&host,&caller,"for (let i=0;i<64;i++) await screen.list_apps(); try { await screen.list_apps(); return 'sent' } catch(e) { return ({code:e.code,nothingSent:e.nothingSent,message:e.message}) }").await;
    assert_eq!(value["nothingSent"], true, "{value}");
    assert_eq!(value["code"], "call_limit", "{value}");
    assert_eq!(app.calls().len(), 64);
}

#[tokio::test]
async fn screen_host_mixed_app_tab_calls_keep_order() {
    use crate::screen::app_port::{AppMethod, fake::FakeApp};
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
    let value = screen_value(&host,&caller,"await screen.list_apps(); let error; try { await screen.listTabs() } catch(e) { error={code:e.code,nothingSent:e.nothingSent} } await screen.list_windows(); return error").await;
    assert_eq!(
        value,
        serde_json::json!({"code":"browser_unavailable","nothingSent":true})
    );
    assert_eq!(
        app.calls().iter().map(|c| c.method).collect::<Vec<_>>(),
        vec![AppMethod::ListApps, AppMethod::ListWindows]
    );
}

#[tokio::test]
async fn screen_host_refuses_forged_previous_turn_and_other_thread_references() {
    use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    app.reply(
        AppMethod::BindApp,
        serde_json::json!({"pid":42,"windowId":7}),
        Effect::NotSent,
    );
    let (dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
    let bound = screen_value(
        &host,
        &caller,
        "return await screen.bind_app({window_id:7})",
    )
    .await;
    let reference = bound["targetRef"].clone();
    assert!(reference["id"].is_string(), "{bound}");
    let try_ref = |reference: &serde_json::Value| {
        format!(
            "try {{ await screen.click({{targetRef:{reference}, x:3,y:4}}); return 'sent' }} catch(e) {{ return ({{code:e.code,nothingSent:e.nothingSent}}) }}"
        )
    };
    let before = app.calls().len();
    let forged = screen_value(
        &host,
        &caller,
        &try_ref(&serde_json::json!({"id":"forged","kind":"app"})),
    )
    .await;
    assert_eq!(
        forged,
        serde_json::json!({"code":"stale_reference","nothingSent":true})
    );
    assert_eq!(app.calls().len(), before);
    host.runtime_update(&thread, |rt| rt.screen_turn_id = Some("next-turn".into()));
    let stale = screen_value(&host, &caller, &try_ref(&reference)).await;
    assert_eq!(
        stale,
        serde_json::json!({"code":"stale_reference","nothingSent":true})
    );
    assert_eq!(app.calls().len(), before);
    let card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Another thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    let other_run = RunId::new("other_run");
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(other_run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let other = Caller {
        thread_id: card.id,
        run_id: other_run,
        process_generation: 1,
        kind: ThreadKind::User,
    };
    let cross_thread = screen_value(&host, &other, &try_ref(&reference)).await;
    assert_eq!(
        cross_thread,
        serde_json::json!({"code":"stale_reference","nothingSent":true})
    );
    assert_eq!(app.calls().len(), before);
}

#[tokio::test]
async fn dropped_screen_request_keeps_started_call_row_before_run_end() {
    use crate::screen::app_port::{
        AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
    };
    struct BlockingApp {
        started: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }
    #[async_trait::async_trait]
    impl AppEngine for BlockingApp {
        async fn readiness(&self, _: &ThreadId) -> AppReadiness {
            AppReadiness::Ready
        }
        async fn call(
            &self,
            _: AppCallCtx,
            _: AppMethod,
            _: serde_json::Value,
        ) -> Result<AppReply, AppError> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(AppReply {
                value: serde_json::json!({}),
                effect: crate::screen::app_port::Effect::Started,
                image: None,
            })
        }
    }
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(BlockingApp {
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let (dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
    host.append(
        &thread,
        vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: caller.run_id.clone(),
            input_ids: vec![],
            generation: 1,
            engine_ref: None,
        })],
    )
    .unwrap();
    let worker = host.clone();
    let invoking = caller.clone();
    let task = tokio::spawn(async move {
        worker
            .mcp()
            .screen_run(
                &invoking,
                serde_json::from_value(
                    serde_json::json!({"code":"return await screen.launch({name:'Example'})"}),
                )
                .unwrap(),
                true,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), app.started.notified())
        .await
        .unwrap();
    task.abort();
    let _ = task.await;
    host.screen_state().supervisor().cancel(thread.as_str());
    app.release.notify_one();
    let guard = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        host.fence_lock(&thread).lock_owned(),
    )
    .await
    .unwrap();
    host.runtime_update(&thread, |rt| rt.active_run = None);
    host.append(
        &thread,
        vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
            run_id: caller.run_id.clone(),
            outcome: goat2_contracts::RunOutcome::Interrupted,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        })],
    )
    .unwrap();
    drop(guard);
    let log = std::fs::read_to_string(
        dir.path()
            .join("threads")
            .join(thread.as_str())
            .join("goat.jsonl"),
    )
    .unwrap();
    assert!(log.contains("item.completed"), "missing cell row: {log}");
    assert!(log.find("item.completed").unwrap() < log.find("run.finished").unwrap());
}

#[tokio::test]
async fn cancelled_in_flight_call_reports_unknown_outcome() {
    use crate::screen::app_port::{
        AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
    };
    struct BlockingApp(tokio::sync::Notify);
    #[async_trait::async_trait]
    impl AppEngine for BlockingApp {
        async fn readiness(&self, _: &ThreadId) -> AppReadiness {
            AppReadiness::Ready
        }
        async fn call(
            &self,
            _: AppCallCtx,
            _: AppMethod,
            _: serde_json::Value,
        ) -> Result<AppReply, AppError> {
            self.0.notify_one();
            std::future::pending().await
        }
    }
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(BlockingApp(tokio::sync::Notify::new()));
    let (_dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
    let worker = host.clone();
    let invoking = caller.clone();
    let task = tokio::spawn(async move {
        worker
            .mcp()
            .screen_run(
                &invoking,
                serde_json::from_value(
                    serde_json::json!({"code":"return await screen.launch({name:'Example'})"}),
                )
                .unwrap(),
                true,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), app.0.notified())
        .await
        .unwrap();
    host.screen_state().supervisor().cancel(thread.as_str());
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap();
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("unexpected result")
    };
    assert_eq!(value["error"]["code"], "unknown_outcome");
    assert_eq!(value["error"]["effectStarted"], true);
    assert_eq!(value["possiblyLandedCallIds"], serde_json::json!([1]));
}

/// G30: the screen_run tool's own registry example (registry.json screen.run, return 1) runs
/// end to end and returns 1.
#[tokio::test]
async fn the_registry_example_cell_returns_its_value() {
    crate::screen::test_support::ensure_helper();
    let registry: serde_json::Value = serde_json::from_str(
        goat2_host_mcp_catalog::SOURCES
            .iter()
            .find(|s| s.name == "registry.json")
            .expect("registry.json source")
            .json,
    )
    .unwrap();
    let entry = registry
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "screen.run")
        .expect("screen.run in the registry");
    let example = entry["examples"][0]["args"].clone();
    assert_eq!(example, serde_json::json!({"code":"return 1"}));
    let (_dir, host, _thread, caller) = test_host();
    let SurfaceResult::Ok { value, .. } = host
        .mcp()
        .screen_run(&caller, serde_json::from_value(example).unwrap(), true)
        .await
    else {
        panic!("unexpected result")
    };
    assert_eq!(value["status"], "completed", "{value}");
    assert_eq!(value["value"], 1, "{value}");
}

/// P3-S (owner 2026-12-01): screen_run says whether tabs are ready, host_status follows the
/// desktop's attachment, and nothing is ready without an attached desktop.
#[tokio::test]
async fn tabs_are_ready_only_while_a_desktop_is_attached() {
    use crate::api::WsHost;
    crate::screen::test_support::ensure_helper();
    let (_dir, host, _thread, caller) = test_host();
    let run = |host: Host, caller: Caller| async move {
        let SurfaceResult::Ok { value, .. } = host
            .mcp()
            .screen_run(
                &caller,
                serde_json::from_value(serde_json::json!({"code":"1"})).unwrap(),
                true,
            )
            .await
        else {
            panic!("unexpected result")
        };
        value["availability"].clone()
    };
    assert_eq!(
        run(host.clone(), caller.clone()).await,
        serde_json::json!([{"kind":"tab","available":false,"reason":"helper_unavailable"}])
    );
    assert!(!host.host_status().unwrap().screen_relay_ready);
    let mut status = host.watch_host_status();
    status.borrow_and_update();
    let relay = host.screen_state().screen_relay().clone();
    relay.serve_for_tests();
    relay.set_environment("env".into());
    let desktop = crate::screen::relay::fake::FakeDesktop::attach(&relay, |_| None);
    assert!(status.has_changed().unwrap(), "attaching wakes host_status");
    assert!(host.host_status().unwrap().screen_relay_ready);
    assert_eq!(
        run(host.clone(), caller.clone()).await,
        serde_json::json!([{"kind":"tab","available":true}])
    );
    relay.detach(desktop.seq);
    assert!(!host.host_status().unwrap().screen_relay_ready);
}

/// #4147: the app entry of screen_run's availability carries the exact readiness code and its
/// next step, so an agent can tell a missing driver from a disabled setting, a missing OS
/// permission or a session without a display (the coarse v1 reason cannot).
#[tokio::test]
async fn screen_run_app_availability_carries_the_exact_code_and_next_step() {
    use crate::screen::app_port::fake::FakeApp;
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    let step = "On this host, run `goat2 computer-use install-driver` to install the driver.";
    app.set_not_ready("computer_use_driver_missing", step);
    let (_dir, host, _thread, caller) = test_host_with_app(Some(app.clone()));
    let SurfaceResult::Ok { value, .. } = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(serde_json::json!({"code": "1"})).unwrap(),
            true,
        )
        .await
    else {
        panic!("expected screen_run ok");
    };
    let entry = value["availability"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["kind"] == "app").cloned())
        .expect("app availability entry");
    assert_eq!(
        entry,
        serde_json::json!({"kind": "app", "available": false, "reason": "helper_unavailable",
            "code": "computer_use_driver_missing", "nextStep": step})
    );

    app.set_ready();
    let SurfaceResult::Ok { value, .. } = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(serde_json::json!({"code": "2"})).unwrap(),
            true,
        )
        .await
    else {
        panic!("expected screen_run ok");
    };
    let entry = value["availability"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["kind"] == "app").cloned())
        .expect("app availability entry");
    assert_eq!(entry, serde_json::json!({"kind": "app", "available": true}));
    host.shutdown().await;
}

/// PR-074: a finished cell never waits on a permission check that has not answered. The app
/// entry comes from the engine's snapshot (pending while the check runs); the full check, which
/// app calls wait for, is never started for a cell that made no app call.
#[tokio::test]
async fn a_completed_cell_never_waits_on_a_stuck_permission_check() {
    use crate::screen::app_port::{
        AppAvailabilityDiagnostic, AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness,
        AppReply,
    };
    const PENDING_STEP: &str = "Computer use permissions are still being checked.";
    struct StuckCheckApp {
        full_check_started: tokio::sync::Notify,
    }
    #[async_trait::async_trait]
    impl AppEngine for StuckCheckApp {
        async fn readiness(&self, _: &ThreadId) -> AppReadiness {
            // The whole permission check, stuck in the OS: it never answers.
            self.full_check_started.notify_one();
            std::future::pending().await
        }
        async fn availability_snapshot(&self, _: &ThreadId) -> AppAvailabilityDiagnostic {
            AppAvailabilityDiagnostic::from_readiness(&AppReadiness::NotReady {
                code: "computer_use_permission_pending",
                next_step: PENDING_STEP,
            })
        }
        async fn call(
            &self,
            _: AppCallCtx,
            _: AppMethod,
            _: serde_json::Value,
        ) -> Result<AppReply, AppError> {
            panic!("a browser-only cell makes no app call")
        }
    }
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(StuckCheckApp {
        full_check_started: tokio::sync::Notify::new(),
    });
    let (_dir, host, _thread, caller) = test_host_with_app(Some(app.clone()));
    let worker = host.clone();
    let cell = tokio::spawn(async move {
        worker
            .mcp()
            .screen_run(
                &caller,
                serde_json::from_value(serde_json::json!({"code": "return 1"})).unwrap(),
                true,
            )
            .await
    });
    let result = tokio::select! {
        biased;
        result = cell => result.unwrap(),
        () = app.full_check_started.notified() => {
            panic!("the completed cell waited on the full permission check")
        }
    };
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("expected screen_run ok");
    };
    assert_eq!(value["status"], "completed", "{value}");
    assert_eq!(value["value"], 1, "{value}");
    let entry = value["availability"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["kind"] == "app").cloned())
        .expect("app availability entry");
    assert_eq!(
        entry,
        serde_json::json!({"kind": "app", "available": false, "reason": "helper_unavailable",
            "code": "computer_use_permission_pending", "nextStep": PENDING_STEP})
    );
    host.shutdown().await;
}

#[tokio::test]
async fn screen_run_availability_reports_phone_readiness_when_phone_engine_configured() {
    crate::screen::test_support::ensure_helper();
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "tok".into(),
        dir.path().display().to_string(),
    );
    let phone_engine = Arc::new(crate::screen::phone_port::Goat2PhoneEngine::new_default());
    opts.phone_engine = Some(phone_engine.clone());
    // Device support is on by default; save a person's opt-out so the host's policy reports phone unavailable.
    std::fs::create_dir_all(dir.path().join("device")).unwrap();
    std::fs::write(
        dir.path().join("device").join("config.json"),
        r#"{"enableDeviceSupport":false,"enableAgentDeviceAccess":false}"#,
    )
    .unwrap();
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();

    let card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Phone availability test".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
                interaction_mode: None,
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    let run_id = RunId::new("run-phone-avail-1");
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        process_generation: 1,
        thread_id: card.id.clone(),
        run_id,
        kind: ThreadKind::User,
    };

    // Device support turned off -> available: false with reason.
    let SurfaceResult::Ok { value, .. } = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(serde_json::json!({"code": "return 1"})).unwrap(),
            true,
        )
        .await
    else {
        panic!("expected screen_run ok");
    };
    let avail = value["availability"]
        .as_array()
        .expect("availability array");
    let phone = avail
        .iter()
        .find(|e| e["kind"] == "phone")
        .expect("phone availability entry must be present");
    assert_eq!(phone["available"], serde_json::json!(false));
    assert!(phone["reason"].as_str().is_some_and(|s| !s.is_empty()));

    // Attach AllowAllPhonePolicy -> available: true.
    phone_engine.attach_access_policy(Arc::new(crate::screen::phone_port::AllowAllPhonePolicy));
    let SurfaceResult::Ok { value, .. } = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(serde_json::json!({"code": "return 2"})).unwrap(),
            true,
        )
        .await
    else {
        panic!("expected screen_run ok");
    };
    let avail = value["availability"]
        .as_array()
        .expect("availability array");
    let phone = avail
        .iter()
        .find(|e| e["kind"] == "phone")
        .expect("phone availability entry must be present");
    assert_eq!(
        phone,
        &serde_json::json!({"kind": "phone", "available": true})
    );
    host.shutdown().await;
}

/// W2-C S2-20 + S2-26: `screen_run` preserves rich cell receipts (`partial`, `journal`,
/// `safety`, `windowsOpened`, `imageMetadata`, `hostErrors`, `hostErrorsMayHaveLanded`,
/// error receipt fields) on both success and failure/partial outcomes, and documents
/// `screen.cursor` in `SCREEN_TARGET_API`.
#[tokio::test]
async fn screen_run_preserves_rich_receipts_partial_journal_safety_windows_and_image_metadata() {
    use crate::screen::app_port::{AppImage, AppMethod, Effect, fake::FakeApp};
    crate::screen::test_support::ensure_helper();
    assert!(
        crate::mcp::SCREEN_TARGET_API.contains(
            "cursor: { state(): Promise<object>; setEnabled(enabled: boolean): Promise<object> };"
        ),
        "SCREEN_TARGET_API must document screen.cursor"
    );

    let png: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x03, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, b'I', b'D', b'A', b'T', 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB4, 0x00, 0x00, 0x00,
        0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];
    let app = Arc::new(FakeApp::new());
    app.reply(
        AppMethod::BindApp,
        serde_json::json!({"pid": 42, "windowId": 7}),
        Effect::NotSent,
    );
    app.reply_with_image(
        AppMethod::Screenshot,
        serde_json::json!({
            "imageRef": "img-shot-1",
            "observationId": "obs-1",
            "regionId": "reg-1",
            "cssWidth": 4,
            "cssHeight": 6,
            "dpr": 2,
            "pointsPerPixel": {"x": 2.0, "y": 2.0},
            "_observed": ["observed:window_opened:9001"]
        }),
        AppImage {
            image_ref: "img-shot-1".into(),
            mime_type: "image/png",
            bytes: png.clone(),
        },
        Effect::NotSent,
    );
    let (_dir, host, _thread, caller) = test_host_with_app(Some(app.clone()));

    // 1. Success path: preserves journal, windowsOpened, and imageMetadata.
    let SurfaceResult::Ok { value, images, .. } = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(serde_json::json!({
                "code": "const a = await screen.app({window_id: 7}); return await a.screenshot();"
            }))
            .unwrap(),
            true,
        )
        .await
    else {
        panic!("expected Ok result");
    };
    assert_eq!(value["status"], "completed", "{value}");
    assert_eq!(images.len(), 1);
    assert_eq!(
        value["windowsOpened"],
        serde_json::json!([{"window_id": 9001}]),
        "{value}"
    );
    assert_eq!(
        value["imageMetadata"],
        serde_json::json!([{
            "imageRef": "img-shot-1",
            "mimeType": "image/png",
            "width": 2,
            "height": 3,
            "byteLen": png.len(),
            "cssWidth": 4,
            "cssHeight": 6,
            "dpr": 0.5,
        }]),
        "{value}"
    );
    assert_eq!(
        value["journal"].as_array().map(Vec::len),
        Some(2),
        "{value}"
    );

    // 2. Failure after an effecting call that may have landed: preserves partial, journal,
    //    safety.possibleCommit, hostErrors, and rich error fields.
    app.reply(
        AppMethod::BindApp,
        serde_json::json!({"pid": 42, "windowId": 7}),
        Effect::NotSent,
    );
    app.reply(
            AppMethod::GetAccessibilityTree,
            serde_json::json!({
                "observationId": "obs-2",
                "mode": "full",
                "indexedText": "[1] AXButton \"Send\"",
                "elements": [{"index": 1, "role": "AXButton", "name": "Send", "ref": {"targetId": "t", "observationId": "obs-2", "index": 1}}]
            }),
            Effect::NotSent,
        );
    app.reply(
        AppMethod::Click,
        serde_json::json!({"sent": true, "_observed": ["observed:window_opened:9002"]}),
        Effect::Started,
    );
    app.fail(AppMethod::TypeText, "downstream_boom", Effect::Unknown);

    let SurfaceResult::Ok { value, .. } = host
            .mcp().screen_run(
                &caller,
                serde_json::from_value(serde_json::json!({
                    "code": "const a = await screen.app({window_id: 7}); await a.observe(); await a.click(1); await a.type('hi');"
                }))
                .unwrap(),
                true,
            )
            .await
        else {
            panic!("expected Ok envelope for failed cell");
        };
    assert_eq!(value["status"], "failed", "{value}");
    assert_eq!(value["safety"]["possibleCommit"], true, "{value}");
    assert_eq!(value["error"]["effectStarted"], true, "{value}");
    assert_eq!(value["error"]["nothingSent"], false, "{value}");
    assert_eq!(value["error"]["safety"]["possibleCommit"], true, "{value}");
    assert!(
        value["partial"]
            .as_array()
            .is_some_and(|arr| arr.len() >= 2),
        "expected partial call receipts: {value}"
    );
    assert!(
        value["journal"]
            .as_array()
            .is_some_and(|arr| arr.len() == 4),
        "expected 4 journal entries: {value}"
    );
    assert_eq!(value["hostErrorsMayHaveLanded"], true, "{value}");
    assert!(
        value["hostErrors"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()),
        "{value}"
    );
    assert_eq!(
        value["windowsOpened"],
        serde_json::json!([{"window_id": 9002}]),
        "{value}"
    );
}

#[tokio::test]
async fn host_initializes_screen_relay_with_local_environment_id_immediately() {
    use crate::screen::relay::TabPort;
    let (_dir, host, _thread, _caller) = test_host();
    let key = host
        .screen_state()
        .screen_relay()
        .thread_key(&ThreadId::new("t1"))
        .expect("screen_relay must have goat2-local environment set at host creation");
    assert_eq!(key.as_str(), "goat2-local:t1");
}

#[tokio::test]
async fn screen_cell_does_not_follow_finished_run() {
    crate::screen::test_support::ensure_helper();
    let (dir, host, thread, caller) = test_host();
    host.append(
        &thread,
        vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: caller.run_id.clone(),
            input_ids: vec![],
            generation: 1,
            engine_ref: None,
        })],
    )
    .unwrap();
    let worker = host.clone();
    let invoking = caller.clone();
    let task = tokio::spawn(async move {
        worker
            .mcp()
            .screen_run(
                &invoking,
                serde_json::from_value(serde_json::json!({"code":"while(true) {}"})).unwrap(),
                true,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if matches!(
                host.screen_state().supervisor().admit(thread.as_str()),
                Err(crate::screen::supervisor::SupervisorError::PendingLimit)
            ) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let guard = host.fence_lock(&thread).lock_owned().await;
    host.screen_state().supervisor().cancel(thread.as_str());
    host.runtime_update(&thread, |rt| rt.active_run = None);
    host.append(
        &thread,
        vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
            run_id: caller.run_id.clone(),
            outcome: goat2_contracts::RunOutcome::Interrupted,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        })],
    )
    .unwrap();
    drop(guard);
    let _ = task.await.unwrap();
    let log = std::fs::read_to_string(
        dir.path()
            .join("threads")
            .join(thread.as_str())
            .join("goat.jsonl"),
    )
    .unwrap();
    let tail = log.split("run.finished").last().unwrap();
    assert!(
        !tail.contains("item.completed"),
        "cell followed run.finished: {log}"
    );
}

#[tokio::test]
async fn handoff_create_opens_secret_request_and_withdraw_closes_it_cleanly() {
    let (_dir, host, thread_id, caller) = test_host();

    // Open a secret request with clientRequestId and wait: false.
    let created = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "GitHub sign-in".into(),
                reason: "Sign in to check release status.".into(),
                placeholder: None,
                delivery: None,
                origin: Some("https://github.com/login?next=/org".into()),
                timeout_ms: Some(120_000),
                client_request_id: Some("gh-login-1".into()),
                wait: Some(false),
            },
        )
        .await;
    let handoff_id = match created {
        SurfaceResult::NeedsHuman { handoff, next, .. } => {
            assert_eq!(handoff.kind, "secret");
            assert_eq!(handoff.title, "GitHub sign-in");
            assert_eq!(handoff.state, "open");
            assert_eq!(handoff.target_path, "handoff.create");
            assert!(handoff.expires_at.is_some());
            assert_eq!(
                next.as_ref().map(|n| (n.after.as_str(), n.path.as_str())),
                Some(("input", "handoff.create"))
            );
            handoff.handoff_id
        }
        other => panic!("expected needs_human, got {other:?}"),
    };

    // Thread fold holds the open value-free secret request with normalized origin.
    let fold = host.store().fold(&thread_id).unwrap();
    assert_eq!(fold.open_requests.len(), 1);
    let opened = &fold.open_requests[0];
    assert_eq!(opened.request_id.as_str(), handoff_id);
    assert_eq!(opened.kind, RequestKind::Secret);
    let secret = opened.secret.as_ref().expect("secret metadata present");
    assert_eq!(secret.site_origin.as_deref(), Some("https://github.com"));

    // Repeating with the same clientRequestId and matching args returns the same open request
    // without duplicating.
    let repeat = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "GitHub sign-in".into(),
                reason: "Sign in to check release status.".into(),
                placeholder: None,
                delivery: None,
                origin: Some("https://github.com".into()),
                timeout_ms: Some(120_000),
                client_request_id: Some("gh-login-1".into()),
                wait: Some(false),
            },
        )
        .await;
    match repeat {
        SurfaceResult::NeedsHuman { handoff, .. } => {
            assert_eq!(handoff.handoff_id, handoff_id);
        }
        other => panic!("expected deduplicated needs_human, got {other:?}"),
    }
    assert_eq!(
        host.store().fold(&thread_id).unwrap().open_requests.len(),
        1
    );

    // Repeating with the same clientRequestId but different arguments while open returns
    // Conflict / idempotency_mismatch.
    let open_mismatch = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "Different secret label".into(),
                reason: "Sign in to check release status.".into(),
                placeholder: None,
                delivery: None,
                origin: Some("https://github.com".into()),
                timeout_ms: Some(120_000),
                client_request_id: Some("gh-login-1".into()),
                wait: Some(false),
            },
        )
        .await;
    match open_mismatch {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::Conflict);
            assert_eq!(error.reason, "idempotency_mismatch");
        }
        other => panic!("expected idempotency_mismatch on open mismatch, got {other:?}"),
    }

    // Another thread cannot withdraw this thread's open handoff.
    let other_card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Other thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: host.options().default_cwd.clone(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    let other_run = RunId::new("run_other_1");
    host.runtime_update(&other_card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(other_run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let other_caller = Caller {
        process_generation: 1,
        thread_id: other_card.id.clone(),
        run_id: other_run,
        kind: ThreadKind::User,
    };
    let cross_thread = host
        .mcp()
        .handoff_withdraw(
            &other_caller,
            HandoffWithdrawArgs {
                handoff_id: handoff_id.clone(),
            },
        )
        .await;
    match cross_thread {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::NotFound);
            assert_eq!(error.reason, "not_found");
        }
        other => panic!("expected not_found on cross-thread withdraw, got {other:?}"),
    }
    assert_eq!(
        host.store().fold(&thread_id).unwrap().open_requests.len(),
        1
    );

    // Withdrawing closes the open request with RequestOutcome::Withdrawn.
    let withdrawn = host
        .mcp()
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: handoff_id.clone(),
            },
        )
        .await;
    match withdrawn {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["handoff"]["handoffId"], handoff_id);
            assert_eq!(value["handoff"]["kind"], "secret");
            assert_eq!(value["handoff"]["state"], "cancelled");
            assert_eq!(value["handoff"]["targetPath"], "handoff.create");
        }
        other => panic!("expected ok withdrawal, got {other:?}"),
    }
    assert!(
        host.store()
            .fold(&thread_id)
            .unwrap()
            .open_requests
            .is_empty()
    );

    // Second withdrawal fails with Conflict (matching v1 Handoffs.withdraw).
    let again = host
        .mcp()
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: handoff_id.clone(),
            },
        )
        .await;
    match again {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::Conflict);
            assert_eq!(error.reason, "conflict");
        }
        other => panic!("expected conflict on second withdraw, got {other:?}"),
    }

    // Repeating handoff.create with the withdrawn clientRequestId and mismatched args fails
    // with Conflict / idempotency_mismatch.
    let resolved_mismatch = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: None,
                label: "GitHub sign-in".into(),
                reason: "Sign in to check release status.".into(),
                placeholder: None,
                delivery: None,
                origin: None,
                timeout_ms: None,
                client_request_id: Some("gh-login-1".into()),
                wait: Some(false),
            },
        )
        .await;
    match resolved_mismatch {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::Conflict);
            assert_eq!(error.reason, "idempotency_mismatch");
        }
        other => panic!("expected idempotency_mismatch on resolved mismatch, got {other:?}"),
    }

    // Repeating handoff.create with the withdrawn clientRequestId and matching args reports
    // cancelled.
    let after = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "GitHub sign-in".into(),
                reason: "Sign in to check release status.".into(),
                placeholder: None,
                delivery: None,
                origin: Some("https://github.com/login".into()),
                timeout_ms: None,
                client_request_id: Some("gh-login-1".into()),
                wait: Some(false),
            },
        )
        .await;
    match after {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["status"], "cancelled");
        }
        other => panic!("expected cancelled status, got {other:?}"),
    }

    // Verify the persisted log has RequestOpened(Secret) and RequestResolved(Withdrawn).
    let lines = host.store().read_after(&thread_id, 0).unwrap();
    assert!(lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::RequestResolved(r)
            if r.request_id.as_str() == handoff_id && r.outcome == RequestOutcome::Withdrawn
    )));
}

#[tokio::test]
async fn handoff_validation_and_withdraw_guards_match_v1() {
    let (_dir, host, thread_id, caller) = test_host();

    // wait:false without clientRequestId is refused.
    let no_key = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: None,
                label: "Webhook secret".into(),
                reason: "Verify payloads.".into(),
                placeholder: None,
                delivery: None,
                origin: None,
                timeout_ms: None,
                client_request_id: None,
                wait: Some(false),
            },
        )
        .await;
    assert!(matches!(
        no_key,
        SurfaceResult::Error { error } if error.code == ErrorCode::InvalidRequest
    ));

    // Login without origin is refused.
    let login_no_origin = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "Site login".into(),
                reason: "Sign in.".into(),
                placeholder: None,
                delivery: None,
                origin: None,
                timeout_ms: None,
                client_request_id: None,
                wait: None,
            },
        )
        .await;
    assert!(matches!(
        login_no_origin,
        SurfaceResult::Error { error } if error.code == ErrorCode::InvalidRequest
    ));

    // origin + delivery:file is refused.
    let origin_and_file = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: None,
                label: "Token".into(),
                reason: "Auth.".into(),
                placeholder: None,
                delivery: Some(RequestSecretDelivery::File),
                origin: Some("https://example.com".into()),
                timeout_ms: None,
                client_request_id: None,
                wait: None,
            },
        )
        .await;
    assert!(matches!(
        origin_and_file,
        SurfaceResult::Error { error } if error.code == ErrorCode::InvalidRequest
    ));

    // Non-http(s) origin is refused and never echoed in the error message.
    let canary = "ftp://CANARY-SECRET-NEVER-ECHO@example.com";
    let bad_origin = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: None,
                label: "Token".into(),
                reason: "Auth.".into(),
                placeholder: None,
                delivery: None,
                origin: Some(canary.into()),
                timeout_ms: None,
                client_request_id: None,
                wait: None,
            },
        )
        .await;
    match bad_origin {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::InvalidRequest);
            assert!(!error.message.contains("CANARY-SECRET-NEVER-ECHO"));
        }
        other => panic!("expected invalid_request, got {other:?}"),
    }

    // Browser/desktop RequestKind::Handoff cannot be withdrawn via handoff.withdraw.
    let browser_handoff = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: RequestId::new("ho_browser_1"),
        run_id: None,
        item_id: None,
        kind: RequestKind::Handoff,
        summary: "Finish sign-in".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: Some(RequestHandoff {
            target: HandoffTarget::Known(HandoffTargetKnown::Browser {
                tab_id: HandoffTargetId::parse("tab-1").unwrap(),
            }),
            title: HandoffTitle::parse("Finish a step in Sign in").unwrap(),
            location: HandoffLocation::parse("The agent's browser tab").unwrap(),
        }),
        code_cell_approval: None,
    };
    host.append(&thread_id, vec![LogEvent::RequestOpened(browser_handoff)])
        .unwrap();
    let refused_browser = host
        .mcp()
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: "ho_browser_1".into(),
            },
        )
        .await;
    assert!(matches!(
        refused_browser,
        SurfaceResult::Error { error }
            if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_request"
    ));

    // Unknown handoffId returns NotFound.
    let missing = host
        .mcp()
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: "sec_missing".into(),
            },
        )
        .await;
    assert!(matches!(
        missing,
        SurfaceResult::Error { error }
            if error.code == ErrorCode::NotFound && error.reason == "not_found"
    ));
}

#[tokio::test]
async fn emergency_stop_cancels_inflight_browser_screen_cell_blocks_new_cells_and_resumes() {
    use goat2_contracts::screen_relay::{
        ScreenRelayEpoch, ScreenRelayValue, ScreenTabOutcome, ScreenTabRequest,
    };
    use goat2_contracts::subscribe::HostFrame;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    crate::screen::test_support::ensure_helper();
    let (_dir, host, thread_id, caller) = test_host();

    let relay = host.screen_state().screen_relay().clone();
    relay.serve_for_tests();
    relay.set_environment("env".into());

    let request_arrived = Arc::new(tokio::sync::Notify::new());
    let cancel_received = Arc::new(tokio::sync::Notify::new());
    let should_reply = Arc::new(AtomicBool::new(false));
    let seq_cell = Arc::new(std::sync::OnceLock::<u64>::new());
    let weak_relay = Arc::downgrade(&relay);

    let req_notify = request_arrived.clone();
    let cancel_notify = cancel_received.clone();
    let reply_flag = should_reply.clone();
    let seq_for_sink = seq_cell.clone();
    let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
        let req_notify = req_notify.clone();
        let cancel_notify = cancel_notify.clone();
        let reply_flag = reply_flag.clone();
        let seq_for_sink = seq_for_sink.clone();
        let weak_relay = weak_relay.clone();
        tokio::spawn(async move {
            let mut frame = frame;
            if gate.admit(&mut frame).is_none() {
                return;
            }
            match frame {
                HostFrame::ScreenTabRequest {
                    id,
                    request: ScreenTabRequest::ListTabs {},
                    ..
                } => {
                    req_notify.notify_waiters();
                    if reply_flag.load(Ordering::Acquire)
                        && let (Some(r), Some(seq)) = (weak_relay.upgrade(), seq_for_sink.get())
                    {
                        r.reply(
                            *seq,
                            &id,
                            ScreenTabOutcome::Ok {
                                tab_ref: None,
                                value: ScreenRelayValue::new(serde_json::json!({"tabs":[]})),
                                truncated: false,
                                receipt: None,
                            },
                        );
                    }
                }
                HostFrame::ScreenTabCancel { .. } => {
                    cancel_notify.notify_waiters();
                }
                _ => {}
            }
        });
        true
    });
    let seq = relay.attach(
        ScreenRelayEpoch::new(crate::screen::relay::fake::EPOCH).unwrap(),
        sink,
    );
    seq_cell.set(seq).unwrap();

    // Launch an in-flight browser screen_run cell that blocks waiting for desktop reply.
    let host_run = host.clone();
    let caller_run = caller.clone();
    let inflight = tokio::spawn(async move {
        host_run
            .mcp()
            .screen_run(
                &caller_run,
                serde_json::from_value(serde_json::json!({
                    "code": "return await screen.listTabs()"
                }))
                .unwrap(),
                true,
            )
            .await
    });

    // Wait for the fake desktop relay to prove the tab request is in-flight before stopping.
    tokio::time::timeout(Duration::from_secs(10), request_arrived.notified())
        .await
        .expect("in-flight listTabs request did not reach relay");

    let cancel_wait = cancel_received.notified();
    tokio::pin!(cancel_wait);
    cancel_wait.as_mut().enable();

    let halted = host.emergency_stop_computer_use("Esc pressed").await;
    assert!(
        halted.contains(&thread_id),
        "expected emergency_stop_computer_use to report halted browser thread {thread_id}, got {halted:?}"
    );

    tokio::time::timeout(Duration::from_secs(5), cancel_wait)
        .await
        .expect("expected HostFrame::ScreenTabCancel on emergency stop");

    let inflight_res = tokio::time::timeout(Duration::from_secs(10), inflight)
        .await
        .expect("in-flight browser cell did not unwind on emergency stop")
        .unwrap();
    let SurfaceResult::Ok { value, .. } = inflight_res else {
        panic!("expected stopped cell receipt, got {inflight_res:?}");
    };
    assert_eq!(value["status"], "stopped", "{value}");
    assert_eq!(
        value["error"]["code"], "computer_use_emergency_stopped",
        "{value}"
    );
    let tab_avail = value["availability"]
        .as_array()
        .and_then(|arr| arr.iter().find(|e| e["kind"] == "tab"))
        .expect("tab availability entry");
    assert_eq!(tab_avail["available"], false, "{tab_avail}");
    assert_eq!(
        tab_avail["code"], "computer_use_emergency_stopped",
        "{tab_avail}"
    );

    // Subsequent screen_run admission must be refused while emergency-stopped.
    let blocked = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(serde_json::json!({"code": "return 1"})).unwrap(),
            true,
        )
        .await;
    match blocked {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::FailedPrecondition);
            assert_eq!(error.reason, "computer_use_emergency_stopped");
        }
        other => panic!("expected FailedPrecondition emergency stop error, got {other:?}"),
    }

    // Explicit resume clears emergency stop and allows browser screen_run again.
    should_reply.store(true, Ordering::Release);
    assert!(host.resume_computer_use_emergency_stop().await);
    let resumed = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(serde_json::json!({
                "code": "return await screen.listTabs()"
            }))
            .unwrap(),
            true,
        )
        .await;
    let SurfaceResult::Ok { value, .. } = resumed else {
        panic!("expected resumed screen_run to succeed, got {resumed:?}");
    };
    assert_eq!(value["status"], "completed", "{value}");
    assert_eq!(value["value"], serde_json::json!({"tabs": []}), "{value}");

    relay.detach(seq);
    host.shutdown().await;
}

#[tokio::test]
async fn physical_esc_control_state_observer_cancels_inflight_browser_screen_cell() {
    use crate::screen::app_port::{
        AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
    };
    use goat2_contracts::ComputerUseControlState;
    use goat2_contracts::screen_relay::{ScreenRelayEpoch, ScreenTabRequest};
    use goat2_contracts::subscribe::HostFrame;
    use std::sync::Mutex;
    use std::time::Duration;

    type ObserverFn = Arc<dyn Fn(ComputerUseControlState) + Send + Sync>;

    struct ObservableEscApp {
        state: Mutex<ComputerUseControlState>,
        observer: Mutex<Option<ObserverFn>>,
    }

    impl ObservableEscApp {
        fn new() -> Self {
            Self {
                state: Mutex::new(ComputerUseControlState::default()),
                observer: Mutex::new(None),
            }
        }

        fn trigger_physical_esc(&self) {
            let next = ComputerUseControlState {
                emergency_stopped: true,
                reason: Some("physical Esc pressed".to_owned()),
                stopped_at: Some(1),
            };
            *self.state.lock().unwrap() = next.clone();
            if let Some(obs) = self.observer.lock().unwrap().clone() {
                obs(next);
            }
        }
    }

    #[async_trait::async_trait]
    impl AppEngine for ObservableEscApp {
        async fn readiness(&self, _thread: &ThreadId) -> AppReadiness {
            AppReadiness::Ready
        }

        async fn call(
            &self,
            _ctx: AppCallCtx,
            _method: AppMethod,
            _args: serde_json::Value,
        ) -> Result<AppReply, AppError> {
            unreachable!("not used in browser-only test")
        }

        fn control_state(&self) -> ComputerUseControlState {
            self.state.lock().unwrap().clone()
        }

        fn set_control_state_observer(&self, observer: ObserverFn) {
            *self.observer.lock().unwrap() = Some(observer);
        }
    }

    crate::screen::test_support::ensure_helper();
    let app = Arc::new(ObservableEscApp::new());
    let (_dir, host, _thread_id, caller) = test_host_with_app(Some(app.clone()));

    let relay = host.screen_state().screen_relay().clone();
    relay.serve_for_tests();
    relay.set_environment("env".into());

    let request_arrived = Arc::new(tokio::sync::Notify::new());
    let cancel_received = Arc::new(tokio::sync::Notify::new());
    let req_notify = request_arrived.clone();
    let cancel_notify = cancel_received.clone();
    let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
        let req_notify = req_notify.clone();
        let cancel_notify = cancel_notify.clone();
        tokio::spawn(async move {
            let mut frame = frame;
            if gate.admit(&mut frame).is_none() {
                return;
            }
            match frame {
                HostFrame::ScreenTabRequest {
                    request: ScreenTabRequest::ListTabs {},
                    ..
                } => req_notify.notify_waiters(),
                HostFrame::ScreenTabCancel { .. } => cancel_notify.notify_waiters(),
                _ => {}
            }
        });
        true
    });
    let seq = relay.attach(
        ScreenRelayEpoch::new(crate::screen::relay::fake::EPOCH).unwrap(),
        sink,
    );

    let host_run = host.clone();
    let caller_run = caller.clone();
    let inflight = tokio::spawn(async move {
        host_run
            .mcp()
            .screen_run(
                &caller_run,
                serde_json::from_value(serde_json::json!({
                    "code": "return await screen.listTabs()"
                }))
                .unwrap(),
                true,
            )
            .await
    });

    tokio::time::timeout(Duration::from_secs(10), request_arrived.notified())
        .await
        .expect("in-flight listTabs request did not reach relay");

    let cancel_wait = cancel_received.notified();
    tokio::pin!(cancel_wait);
    cancel_wait.as_mut().enable();

    // Simulate physical Esc originating inside AppEngine (without calling Host::emergency_stop_computer_use).
    app.trigger_physical_esc();

    tokio::time::timeout(Duration::from_secs(5), cancel_wait)
        .await
        .expect("physical Esc observer must cancel in-flight browser tab request");

    let inflight_res = tokio::time::timeout(Duration::from_secs(10), inflight)
        .await
        .expect("in-flight browser cell did not unwind on physical Esc")
        .unwrap();
    let SurfaceResult::Ok { value, .. } = inflight_res else {
        panic!("expected stopped cell receipt, got {inflight_res:?}");
    };
    assert_eq!(value["status"], "stopped", "{value}");
    assert_eq!(
        value["error"]["code"], "computer_use_emergency_stopped",
        "{value}"
    );

    let blocked = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(serde_json::json!({"code": "return 1"})).unwrap(),
            true,
        )
        .await;
    match blocked {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::FailedPrecondition);
            assert_eq!(error.reason, "computer_use_emergency_stopped");
        }
        other => panic!("expected FailedPrecondition emergency stop error, got {other:?}"),
    }

    relay.detach(seq);
    host.shutdown().await;
}

#[tokio::test]
async fn concurrent_resume_cannot_erase_newer_emergency_stop() {
    use crate::screen::app_port::{
        AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
    };
    use goat2_contracts::ComputerUseControlState;
    use std::sync::Mutex;
    use std::time::Duration;

    type ObserverFn = Arc<dyn Fn(ComputerUseControlState) + Send + Sync>;

    struct BarrierResumeApp {
        state: Mutex<ComputerUseControlState>,
        observer: Mutex<Option<ObserverFn>>,
        resume_entered: Arc<tokio::sync::Notify>,
        allow_resume_finish: Arc<tokio::sync::Notify>,
    }

    impl BarrierResumeApp {
        fn new() -> Self {
            Self {
                state: Mutex::new(ComputerUseControlState {
                    emergency_stopped: true,
                    reason: Some("initial stop".to_owned()),
                    stopped_at: Some(1),
                }),
                observer: Mutex::new(None),
                resume_entered: Arc::new(tokio::sync::Notify::new()),
                allow_resume_finish: Arc::new(tokio::sync::Notify::new()),
            }
        }

        fn trigger_esc(&self) {
            let next = ComputerUseControlState {
                emergency_stopped: true,
                reason: Some("Esc during resume".to_owned()),
                stopped_at: Some(2),
            };
            *self.state.lock().unwrap() = next.clone();
            if let Some(obs) = self.observer.lock().unwrap().clone() {
                obs(next);
            }
        }
    }

    #[async_trait::async_trait]
    impl AppEngine for BarrierResumeApp {
        async fn readiness(&self, _thread: &ThreadId) -> AppReadiness {
            AppReadiness::Ready
        }

        async fn call(
            &self,
            _ctx: AppCallCtx,
            _method: AppMethod,
            _args: serde_json::Value,
        ) -> Result<AppReply, AppError> {
            unreachable!("not used in resume race test")
        }

        fn control_state(&self) -> ComputerUseControlState {
            self.state.lock().unwrap().clone()
        }

        fn set_control_state_observer(&self, observer: ObserverFn) {
            *self.observer.lock().unwrap() = Some(observer);
        }

        async fn resume_emergency_stop(&self) -> bool {
            // Mirror real AppEngine::resume_from_emergency_stop ordering: clear pause state first,
            // then invoke control_state_observer(false) later without holding the pause lock.
            let resumed_state = ComputerUseControlState::default();
            *self.state.lock().unwrap() = resumed_state.clone();
            self.resume_entered.notify_waiters();
            self.allow_resume_finish.notified().await;
            if let Some(obs) = self.observer.lock().unwrap().clone() {
                obs(resumed_state);
            }
            true
        }
    }

    let app = Arc::new(BarrierResumeApp::new());
    let (_dir, host, _thread_id, caller) = test_host_with_app(Some(app.clone()));
    assert!(host.is_computer_use_emergency_stopped());

    let host_for_resume = host.clone();
    let resume_task =
        tokio::spawn(async move { host_for_resume.resume_computer_use_emergency_stop().await });

    tokio::time::timeout(Duration::from_secs(5), app.resume_entered.notified())
        .await
        .expect("resume did not enter barrier");

    // Fire physical Esc AFTER resume cleared internal pause state, BEFORE resume invokes its
    // stale control_state_observer(false) callback.
    app.trigger_esc();
    assert!(host.is_computer_use_emergency_stopped());
    assert!(
        host.screen_state()
            .computer_use_state()
            .borrow()
            .emergency_stopped
    );

    app.allow_resume_finish.notify_waiters();
    let resumed = tokio::time::timeout(Duration::from_secs(5), resume_task)
        .await
        .expect("resume task timed out")
        .unwrap();
    assert!(
        !resumed,
        "a resume superseded by a newer emergency stop must return false"
    );
    assert!(
        host.is_computer_use_emergency_stopped(),
        "stale resume must never erase a newer emergency stop"
    );
    assert!(
        host.screen_state()
            .computer_use_state()
            .borrow()
            .emergency_stopped,
        "published computer_use_state must remain emergency_stopped=true after stale false callback"
    );

    // Even a late stale observer(false) callback arriving outside resume_computer_use_emergency_stop
    // while AppEngine::control_state() is emergency_stopped=true must be ignored.
    if let Some(obs) = app.observer.lock().unwrap().clone() {
        obs(ComputerUseControlState::default());
    }
    assert!(
        host.screen_state()
            .computer_use_state()
            .borrow()
            .emergency_stopped,
        "stale observer(false) must never overwrite an active emergency stop"
    );

    let blocked = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(serde_json::json!({"code": "return 1"})).unwrap(),
            true,
        )
        .await;
    match blocked {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::FailedPrecondition);
            assert_eq!(error.reason, "computer_use_emergency_stopped");
        }
        other => panic!("expected computer_use_emergency_stopped, got {other:?}"),
    }

    host.shutdown().await;
}

/// A long return and a long console: the agent gets both ends and, in full access, a file with the
/// whole redacted text. The engine hears what a finished cell showed.
#[tokio::test]
async fn long_cell_output_keeps_both_ends_and_a_full_access_agent_gets_the_file() {
    use crate::screen::app_port::{
        AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
    };
    #[derive(Default)]
    struct Listening(std::sync::Mutex<Vec<serde_json::Value>>);
    #[async_trait::async_trait]
    impl AppEngine for Listening {
        async fn readiness(&self, _: &ThreadId) -> AppReadiness {
            AppReadiness::Ready
        }
        async fn note_cell_shown(&self, _: &ThreadId, value: &serde_json::Value) {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(value.clone());
        }
        async fn call(
            &self,
            _: AppCallCtx,
            _: AppMethod,
            _: serde_json::Value,
        ) -> Result<AppReply, AppError> {
            unreachable!("the cell calls no app")
        }
    }
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(Listening::default());
    let run = async |(_, host, _, caller): &(tempfile::TempDir, Host, ThreadId, Caller),
                     code: &str| {
        let request = serde_json::from_value(serde_json::json!({ "code": code })).unwrap();
        let SurfaceResult::Ok { value, .. } = host.mcp().screen_run(caller, request, true).await
        else {
            panic!("the cell did not answer")
        };
        value
    };
    let token = ["sk", "-ant-", "api03-", &"a1B2c3D4".repeat(6)].concat();
    let long =
        format!("return {{ log: 'first\\n' + 'row of text\\n'.repeat(2500) + '{token}\\nlast' }}");

    // Not full access: both ends, the counts and no path.
    let asking = test_host_in_mode(Some(app.clone()), RuntimeMode::ApprovalRequired);
    let value = run(&asking, &long).await;
    let log = value["value"]["log"].as_str().unwrap();
    assert!(log.starts_with("first\n") && log.ends_with("\nlast"));
    assert!(log.len() < 17 * 1024 && log.contains("lines left out"));
    let cut = &value["shortened"][0];
    assert_eq!(cut["at"], "value.log");
    assert!(cut["omittedLines"].as_u64().is_some_and(|n| n > 1000));
    assert!(cut.get("path").is_none(), "{cut}");
    assert_eq!(value["truncated"], serde_json::json!(["text"]));

    let full = test_host_in_mode(Some(app.clone()), RuntimeMode::FullAccess);
    let value = run(&full, &long).await;
    let path = value["shortened"][0]["path"].as_str().expect("a path");
    let whole = std::fs::read_to_string(path).unwrap();
    assert!(whole.starts_with("first\n") && whole.ends_with("\nlast"));
    assert_eq!(whole.matches("row of text").count(), 2500);
    assert!(!whole.contains(&token) && !value.to_string().contains(&token));

    let value = run(
        &full,
        "for (let n = 0; n < 300; n++) console.log('line ' + n); return 1",
    )
    .await;
    let shown = value["console"].as_array().unwrap();
    assert_eq!(shown.first().unwrap(), "line 0");
    assert_eq!(shown.last().unwrap(), "line 299");
    let cut = &value["shortened"][0];
    assert_eq!(cut["at"], "console");
    let whole = std::fs::read_to_string(cut["path"].as_str().unwrap()).unwrap();
    assert_eq!(whole.lines().count(), 300);
    assert!(value.get("consoleAll").is_none());

    // The engine heard the shortened values of the two finished cells, not of the cut-off one.
    let heard = app.0.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(heard.len(), 2);
    assert!(heard[0]["log"].as_str().unwrap().contains("lines left out"));
}

/// An app engine that is busy for another thread does not hold up a finished cell, and the answer says
/// where the cell's time went.
#[tokio::test]
async fn a_busy_engine_does_not_hold_up_a_finished_cell_and_the_time_adds_up() {
    use crate::screen::app_port::{
        AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
    };
    struct Busy;
    #[async_trait::async_trait]
    impl AppEngine for Busy {
        async fn readiness(&self, _: &ThreadId) -> AppReadiness {
            AppReadiness::Ready
        }
        async fn note_cell_shown(&self, _: &ThreadId, _: &serde_json::Value) {
            std::future::pending().await
        }
        async fn call(
            &self,
            _: AppCallCtx,
            _: AppMethod,
            _: serde_json::Value,
        ) -> Result<AppReply, AppError> {
            unreachable!("the cell calls no app")
        }
    }
    crate::screen::test_support::ensure_helper();
    let (_dir, host, thread, caller) =
        test_host_in_mode(Some(Arc::new(Busy)), RuntimeMode::FullAccess);
    let request = serde_json::from_value(serde_json::json!({ "code": "return 7" })).unwrap();
    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        host.mcp().screen_run(&caller, request, true),
    )
    .await
    .expect("the finished cell waited for the engine");
    let SurfaceResult::Ok { value, .. } = answer else {
        panic!("the cell did not answer")
    };
    assert_eq!(value["value"], 7);
    let part = |key: &str| value["timing"][key].as_u64().expect(key);
    assert!(part("finishMs") >= 1000, "{}", value["timing"]);
    let sum: u64 = ["slotMs", "startMs", "laneMs", "runMs", "finishMs"]
        .into_iter()
        .map(part)
        .sum();
    let stored = host
        .store()
        .read_after(&thread, 0)
        .unwrap()
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::ItemCompleted(done) => match done.item.body {
                goat2_contracts::TurnItemBody::ScreenCell { duration_ms, .. } => Some(duration_ms),
                _ => None,
            },
            _ => None,
        })
        .expect("the stored cell");
    assert_eq!(sum, stored, "{}", value["timing"]);
}

/// A saved answer goes into the thread's folder, and only for an agent that may read it there.
#[tokio::test]
async fn a_saved_answer_is_for_a_full_access_agent_only() {
    let (_dir, host, thread, _) = test_host_in_mode(None, RuntimeMode::ApprovalRequired);
    let asking = McpHost::write_tool_output(host.mcp(), &thread, "mcp-1.txt", "줄");
    assert_eq!(asking, None);

    let (dir, host, thread, _) = test_host_in_mode(None, RuntimeMode::FullAccess);
    let path = McpHost::write_tool_output(host.mcp(), &thread, "mcp-1.txt", "줄").unwrap();
    let folder = dir.path().join("threads").join(thread.as_str());
    assert!(path.starts_with(folder.join("scratch")));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "줄");
}

/// A code cell read memory into a global; a screen cell of the same process returns it.
#[tokio::test]
async fn a_screen_cell_of_a_thread_with_private_answers_gets_no_file() {
    crate::screen::test_support::ensure_helper();
    let (dir, host, thread, caller) = test_host_in_mode(None, RuntimeMode::FullAccess);
    let long = async || {
        let code = serde_json::json!({"code": "return 'row of text\\n'.repeat(2500)"});
        let request = serde_json::from_value(code).unwrap();
        let SurfaceResult::Ok { value, .. } = host.mcp().screen_run(&caller, request, true).await
        else {
            panic!("the cell did not answer")
        };
        value["shortened"][0].clone()
    };
    assert!(long().await["path"].is_string());
    let files = || walk_files(&dir.path().join("tool-output"));
    let before = files();
    McpHost::mark_private_cells(host.mcp(), &thread);
    let cut = long().await;
    assert!(
        cut["omittedLines"].is_u64() && cut.get("path").is_none(),
        "{cut}"
    );
    assert_eq!(files(), before);
    host.shutdown().await;
}

fn walk_files(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => walk_files(&entry.path()),
            _ => 1,
        })
        .sum()
}
