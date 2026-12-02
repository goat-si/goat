use std::sync::Arc;

use goat2_contracts::{
    LogEvent, ModelSelection, RequestId, RunId, RuntimeMode, ThreadId, ThreadKind,
};

use super::screen::{attached_images, image_size};
use crate::api::{Caller, McpHost, SurfaceResult};
use crate::core::commands::{NewThread, create_thread};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

pub(super) fn test_host() -> (tempfile::TempDir, Host, ThreadId, Caller) {
    test_host_with_app(None)
}
pub(super) fn test_host_with_app(
    app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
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
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
            },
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

pub(super) async fn screen_value(host: &Host, caller: &Caller, code: &str) -> serde_json::Value {
    let result = host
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

#[test]
fn only_a_completed_cell_carries_the_images_it_returned() {
    use crate::screen::app_port::AppImage;
    use goat2_contracts::ScreenRunStatus;
    let image = |r: &str| AppImage {
        image_ref: r.into(),
        mime_type: "image/png",
        bytes: vec![1, 2, 3],
    };
    let held = || vec![image("a"), image("b")];
    let returned = serde_json::json!({"shot": {"imageRef": "a"}, "list": ["x"]});
    assert_eq!(
        attached_images(ScreenRunStatus::Completed, Some(&returned), held()),
        vec![image("a")]
    );
    for status in [
        ScreenRunStatus::Failed,
        ScreenRunStatus::Stopped,
        ScreenRunStatus::Deadline,
        ScreenRunStatus::ResourceExhausted,
    ] {
        assert!(
            attached_images(status.clone(), Some(&returned), held()).is_empty(),
            "{status:?} carries no images"
        );
    }
    assert!(attached_images(ScreenRunStatus::Completed, None, held()).is_empty());
}

/// Screenshots reach the live result only when the cell returns their imageRef, and never
/// appear in the serialized (logged or JSON) form of the result.
#[tokio::test]
async fn screen_images_attach_only_when_the_cell_returns_their_ref() {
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
    let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
    let run = |code: &'static str| {
        let host = host.clone();
        let caller = caller.clone();
        async move {
            host.screen_run(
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
    let serialized = serde_json::to_string(&returned).unwrap();
    assert!(!serialized.contains("images"), "{serialized}");
    assert!(!serialized.contains("PNG"), "image bytes never serialize");

    let dropped = run("await screen.list_apps(); return 'not returned'").await;
    let SurfaceResult::Ok { value, images, .. } = &dropped else {
        panic!("{dropped:?}")
    };
    assert_eq!(value["status"], "completed", "{value}");
    assert!(
        images.is_empty(),
        "an image the cell did not return is dropped"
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
    let size = |mime: &str, bytes: &[u8]| image_size(mime, bytes).map(|(w, h)| (w.get(), h.get()));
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
        .screen_run(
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
        .inner
        .store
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
            .inner
            .assets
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
            host.screen_run(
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
