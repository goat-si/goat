use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_contracts::{RunId, ThreadId};
use serde_json::json;

use super::*;
use crate::cua::approvals::AppAnswer;
use crate::cua::desktop::bound::BoundWindow;
use crate::cua::desktop::frames::Rect;
use crate::cua::desktop::target_points::ScreenshotBasis;
use crate::cua::driver::image_size;
use crate::screen::app_port::{AppBinding, AppCallCtx, AppEngine, AppImage, AppLimits, AppMethod};

#[derive(Default)]
struct DummyDesk;

#[async_trait::async_trait]
impl ApprovalDesk for DummyDesk {
    async fn ask(&self, _thread: &ThreadId, _run: &RunId, _app: &str) -> Result<(), ()> {
        Ok(())
    }
    async fn answer(&self, _thread: &ThreadId, _run: &RunId, _app: &str) -> Option<AppAnswer> {
        None
    }
}

fn make_png(width: u32, height: u32) -> Vec<u8> {
    let mut img = image::RgbImage::new(width, height);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = image::Rgb([(x % 251) as u8, (y % 251) as u8, ((x + y) % 251) as u8]);
    }
    let mut buf = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
        .unwrap();
    buf
}

fn make_jpeg(width: u32, height: u32) -> Vec<u8> {
    let mut img = image::RgbImage::new(width, height);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = image::Rgb([(x % 239) as u8, (y % 239) as u8, 128]);
    }
    let mut buf = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut buf), 85);
    enc.encode(img.as_raw(), width, height, image::ExtendedColorType::Rgb8)
        .unwrap();
    buf
}

fn remote_ctx(thread: &str, run: &str, pid: i64, target_id: &str) -> AppCallCtx {
    AppCallCtx {
        thread: ThreadId::new(thread.to_owned()),
        run_id: RunId::new(run.to_owned()),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-remote".to_owned(),
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        limits: AppLimits::default(),
        binding: Some(AppBinding { pid, window_id: 7 }),
        target_ref: Some(json!({
            "id": target_id,
            "kind": "app",
            "environmentId": "env-remote",
            "runId": run,
            "turnId": "turn-1",
            "generation": 1
        })),
        binding_hints: Default::default(),
        secret_requests: Default::default(),
    }
}

#[test]
fn remote_admin_apps_and_tools_are_blocked_while_ordinary_apps_and_tools_pass() {
    for blocked in [
        "com.apple.Terminal",
        "com.googlecode.iterm2",
        "dev.warp.Warp-Stable",
        "io.alacritty",
        "net.kovidgoyal.kitty",
        "com.mitchellh.ghostty",
        "com.apple.systempreferences",
        "com.apple.ActivityMonitor",
        "com.apple.Console",
        "com.apple.DiskUtility",
        "com.apple.ScriptEditor2",
        "powershell",
        "pwsh",
        "cmd.exe",
        "wt.exe",
        "conhost.exe",
        "gnome-terminal",
        "konsole",
        "xterm",
        "alacritty",
        "kitty",
        "wezterm",
        "xfce4-terminal",
        "regedit",
        "taskmgr",
        "mmc",
        "systemsettings",
        "control.exe",
        "/usr/bin/gnome-terminal",
        "com.1password.1password",
    ] {
        assert!(
            is_remote_blocked_app(blocked),
            "expected remote app to be blocked: {blocked}"
        );
    }

    for allowed in [
        "com.apple.TextEdit",
        "com.apple.Notes",
        "org.mozilla.firefox",
    ] {
        assert!(
            !is_remote_blocked_app(allowed),
            "ordinary app should not be remote-blocked: {allowed}"
        );
    }

    for blocked_tool in [
        "run_command",
        "shell",
        "terminal",
        "sudo",
        "install_driver",
        "set_config",
        "kill_app",
        "clipboard_read",
        "clipboard_write",
        "browser_download",
        "run_script",
    ] {
        assert!(
            is_remote_blocked_tool(blocked_tool),
            "expected remote tool to be blocked: {blocked_tool}"
        );
    }

    for allowed_tool in ["click", "type_text", "get_window_state", "list_windows"] {
        assert!(
            !is_remote_blocked_tool(allowed_tool),
            "ordinary CUA tool should not be blocked: {allowed_tool}"
        );
    }
}

#[tokio::test]
async fn remote_caller_blocks_admin_apps_and_enforces_explicit_approval_and_revoke_on_stop() {
    let engine = CuaAppEngine::new(None, None, Arc::new(DummyDesk));
    let (thread, run) = goat2_contracts::remote_app_owner_ids("node-r", "thr_r", "run_r");
    let tid = ThreadId::new(thread.clone());
    {
        let mut inner = engine.inner.lock().await;
        inner.bindings.insert(
            (tid.clone(), 100, 7),
            (
                "com.apple.Terminal".into(),
                Some("com.apple.Terminal".into()),
            ),
        );
        inner.bindings.insert(
            (tid.clone(), 101, 7),
            (
                "com.apple.TextEdit".into(),
                Some("com.apple.TextEdit".into()),
            ),
        );
    }

    // 1. Admin app is blocked with `remote_admin_tool_blocked` even without explicit approval mode.
    let err = engine
        .call(
            remote_ctx(&thread, &run, 100, "t-term"),
            AppMethod::Click,
            json!({"x": 1, "y": 1}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "remote_admin_tool_blocked");
    assert_eq!(err.effect(), Effect::NotSent);

    // Pre-lock call with admin bundleId in args is also blocked immediately.
    let err_pre = engine
        .call(
            remote_ctx(&thread, &run, 100, "t-term-launch"),
            AppMethod::LaunchApp,
            json!({"bundleId": "com.apple.Terminal"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err_pre.code(), "remote_admin_tool_blocked");

    // 2. Explicit remote approval policy: deny -> grant -> revoke on stop.
    engine.set_require_remote_approval(true);
    let denied = engine
        .call(
            remote_ctx(&thread, &run, 101, "t-edit"),
            AppMethod::Click,
            json!({"x": 1, "y": 1}),
        )
        .await
        .unwrap_err();
    assert_eq!(denied.code(), "remote_approval_required");
    assert_eq!(denied.effect(), Effect::NotSent);

    engine.grant_remote_approval(&thread, "com.apple.TextEdit");
    let after_grant = engine
        .call(
            remote_ctx(&thread, &run, 101, "t-edit"),
            AppMethod::Click,
            json!({"x": 1, "y": 1}),
        )
        .await
        .unwrap_err();
    assert!(
        !matches!(
            after_grant.code(),
            "remote_approval_required" | "remote_admin_tool_blocked"
        ),
        "granted remote caller should pass approval gate, got: {}",
        after_grant.code()
    );

    // Populate lease, foreground lease, live control, and bound target, then invoke stop_remote_thread.
    {
        let mut inner = engine.inner.lock().await;
        inner.leases.record_use(
            &tid,
            &AppNeed::App {
                pid: 101,
                window_id: 7,
                app: Some("com.apple.TextEdit".into()),
            },
            now_ms(),
        );
        inner
            .foreground_window_leases
            .insert((tid.clone(), RunId::new(run.clone()), 7));
    }
    engine.activity_handle().touch_session(&tid);
    let epoch_before = engine.hard_stop_epoch.load(Ordering::SeqCst);

    engine.stop_remote_thread(&thread).await;

    assert!(
        engine.hard_stop_epoch.load(Ordering::SeqCst) > epoch_before,
        "stop_remote_thread must bump hard_stop_epoch"
    );
    {
        let inner = engine.inner.lock().await;
        assert!(
            !inner.bindings.keys().any(|(t, _, _)| t == &tid),
            "remote bindings must be removed on stop"
        );
        assert!(
            !inner.bound.keys().any(|(t, _)| t == &tid),
            "remote bound targets must be removed on stop"
        );
        assert!(
            !inner
                .foreground_window_leases
                .iter()
                .any(|(t, _, _)| t == &tid),
            "remote foreground leases must be cleared on stop"
        );
        assert!(
            inner
                .leases
                .app_holders(&ThreadId::new("other"), now_ms())
                .is_empty(),
            "remote app leases must be released on stop"
        );
    }

    // Re-inserting binding without re-granting must fail closed with `remote_approval_required`.
    engine.inner.lock().await.bindings.insert(
        (tid.clone(), 101, 7),
        (
            "com.apple.TextEdit".into(),
            Some("com.apple.TextEdit".into()),
        ),
    );
    let after_stop = engine
        .call(
            remote_ctx(&thread, &run, 101, "t-edit-2"),
            AppMethod::Click,
            json!({"x": 1, "y": 1}),
        )
        .await
        .unwrap_err();
    assert_eq!(after_stop.code(), "remote_approval_required");
}

#[test]
fn cap_screenshot_jpeg_caps_landscape_and_portrait_and_transcodes_png_and_updates_basis() {
    // 1. Oversized landscape PNG (2400x1200) -> 1568x784 JPEG.
    let land_png = AppImage {
        image_ref: "img-land".into(),
        mime_type: "image/png",
        bytes: make_png(2400, 1200),
    };
    let capped_land = cap_screenshot_jpeg(land_png, REMOTE_SCREENSHOT_MAX_EDGE);
    assert_eq!(capped_land.mime_type, "image/jpeg");
    assert_eq!(image_size(&capped_land.bytes), Some((1568, 784)));

    // 2. Oversized portrait JPEG (1000x2000) -> 784x1568 JPEG.
    let port_jpeg = AppImage {
        image_ref: "img-port".into(),
        mime_type: "image/jpeg",
        bytes: make_jpeg(1000, 2000),
    };
    let capped_port = cap_screenshot_jpeg(port_jpeg, REMOTE_SCREENSHOT_MAX_EDGE);
    assert_eq!(capped_port.mime_type, "image/jpeg");
    assert_eq!(image_size(&capped_port.bytes), Some((784, 1568)));

    // 3. Small PNG (320x200) -> transcoded to JPEG at 320x200.
    let small_png = AppImage {
        image_ref: "img-small".into(),
        mime_type: "image/png",
        bytes: make_png(320, 200),
    };
    let capped_small = cap_screenshot_jpeg(small_png, REMOTE_SCREENSHOT_MAX_EDGE);
    assert_eq!(capped_small.mime_type, "image/jpeg");
    assert_eq!(image_size(&capped_small.bytes), Some((320, 200)));

    // 4. apply_remote_screenshot_cap scales ScreenshotBasis and reply metadata consistently.
    let mut bound = BoundWindow::new(json!({"id": "t1"}), 42, 7, "com.apple.TextEdit".into());
    let basis = ScreenshotBasis {
        region_id: "r1".into(),
        basis: Rect {
            x: 0.0,
            y: 0.0,
            w: 1200.0,
            h: 600.0,
        },
        pixel_width: 2400.0,
        pixel_height: 1200.0,
        scale: 2.0,
        capture_id: None,
        point_basis: None,
        point_basis_missing: None,
    };
    bound.screenshots.insert("r1".into(), basis.clone());
    bound.latest_screenshot = Some(basis);
    let mut value = json!({
        "mimeType": "image/png",
        "pixelWidth": 2400,
        "pixelHeight": 1200,
        "scale": 2.0,
        "pointsPerPixel": {"x": 0.5, "y": 0.5}
    });
    let big = AppImage {
        image_ref: "img-basis".into(),
        mime_type: "image/png",
        bytes: make_png(2400, 1200),
    };
    let out = apply_remote_screenshot_cap(Some(&mut bound), &mut value, big);
    assert_eq!(out.mime_type, "image/jpeg");
    let updated = bound.latest_screenshot.as_ref().unwrap();
    assert_eq!(updated.pixel_width, 1568.0);
    assert_eq!(updated.pixel_height, 784.0);
    assert!((updated.scale - (1568.0 / 1200.0)).abs() < 1e-6);
    assert_eq!(bound.screenshots["r1"].pixel_width, 1568.0);
    assert_eq!(value["mimeType"], "image/jpeg");
    assert_eq!(value["pixelWidth"], 1568);
    assert_eq!(value["pixelHeight"], 784);
}
