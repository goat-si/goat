use super::*;
use crate::cua::driver_setup::DriverMissingCause;
use crate::cua::manifest::capability_manifest;
use crate::screen::app_port::{AppBinding, AppLimits};
include!("../browser_surface_tests.rs");

#[cfg(unix)]
impl CuaAppEngine {
    /// A group of key presses, as the cell's Promise.all of app.press sends it.
    async fn call_press_key_batch(
        &self,
        calls: &[(AppCallCtx, Value)],
    ) -> Option<Vec<Result<AppReply, AppError>>> {
        let calls: Vec<_> = calls
            .iter()
            .map(|(ctx, args)| (ctx.clone(), AppMethod::PressKey, args.clone()))
            .collect();
        self.call_action_batch(&calls).await
    }
}

#[cfg(unix)]
const TEST_HELPER_BUNDLE_ID: &str = "si.goat.goat2.dev.computer-use";

fn desk_with(answer: Option<AppAnswer>) -> Arc<Desk> {
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = answer;
    desk
}

#[cfg(unix)]
fn desk_full_access() -> Arc<Desk> {
    let desk = Arc::new(Desk::default());
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    desk
}

#[cfg(unix)]
fn ctx_at(call_id: u64) -> AppCallCtx {
    let mut c = bound_ctx();
    c.call_id = call_id;
    c
}

#[cfg(unix)]
fn make_driver_launch(dir: &std::path::Path, log: &std::path::Path, extra: &str) -> DriverLaunch {
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, log, extra);
    DriverLaunch {
        executable: write_fake_mcp_executable(dir, "fake-driver", &script),
        state_dir: dir.join("cua"),
        helper: None,
    }
}

#[cfg(unix)]
fn make_helper_app(
    dir: &std::path::Path,
    executable: std::path::PathBuf,
) -> super::super::driver::HelperApp {
    super::super::driver::HelperApp {
        app: dir.join("FakeHelper.app"),
        executable,
        bundle_id: TEST_HELPER_BUNDLE_ID.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    }
}

#[cfg(unix)]
fn make_helper_launch(dir: &std::path::Path, log: &std::path::Path, extra: &str) -> DriverLaunch {
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(TEST_HELPER_BUNDLE_ID),
        log,
        extra,
    );
    let exe = write_fake_mcp_executable(dir, "fake-helper", &script);
    DriverLaunch::through(make_helper_app(dir, exe), dir.join("cua"))
}

#[cfg(unix)]
async fn bind_textedit(engine: &CuaAppEngine, log: &std::path::Path) -> AppReply {
    wait_fake_driver_startup(
        log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind")
}

#[cfg(unix)]
struct DriverRig {
    dir: tempfile::TempDir,
    log: std::path::PathBuf,
    desk: Arc<Desk>,
    engine: Arc<CuaAppEngine>,
}

#[cfg(unix)]
impl DriverRig {
    fn plain_with(desk: Arc<Desk>, make_extra: impl FnOnce(&std::path::Path) -> String) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("cua-test-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = make_extra(dir.path());
        let launch = make_driver_launch(dir.path(), &log, &extra);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk.clone()));
        Self {
            dir,
            log,
            desk,
            engine,
        }
    }

    fn helper_with(desk: Arc<Desk>, make_extra: impl FnOnce(&std::path::Path) -> String) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("cua-test-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = make_extra(dir.path());
        let launch = make_helper_launch(dir.path(), &log, &extra);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk.clone()));
        Self {
            dir,
            log,
            desk,
            engine,
        }
    }

    fn plain(extra: &str, desk: Arc<Desk>) -> Self {
        Self::plain_with(desk, |_| extra.to_owned())
    }

    fn helper(extra: &str, desk: Arc<Desk>) -> Self {
        Self::helper_with(desk, |_| extra.to_owned())
    }

    async fn bound(extra: &str) -> Self {
        let rig = Self::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
        bind_textedit(&rig.engine, &rig.log).await;
        rig
    }

    async fn bound_with(make_extra: impl FnOnce(&std::path::Path) -> String) -> Self {
        let rig = Self::plain_with(desk_with(Some(AppAnswer::AlwaysAllow)), make_extra);
        bind_textedit(&rig.engine, &rig.log).await;
        rig
    }

    async fn bound_full_access(extra: &str) -> Self {
        let rig = Self::plain(extra, desk_full_access());
        bind_textedit(&rig.engine, &rig.log).await;
        rig
    }

    async fn bound_helper(extra: &str, answer: AppAnswer) -> Self {
        let rig = Self::helper(extra, desk_with(Some(answer)));
        bind_textedit(&rig.engine, &rig.log).await;
        rig
    }

    async fn bound_helper_with(
        answer: AppAnswer,
        make_extra: impl FnOnce(&std::path::Path) -> String,
    ) -> Self {
        let rig = Self::helper_with(desk_with(Some(answer)), make_extra);
        bind_textedit(&rig.engine, &rig.log).await;
        rig
    }
}

#[cfg(unix)]
fn read_jsonl(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

#[cfg(unix)]
fn read_overlay_cmds(path: &std::path::Path) -> Vec<Value> {
    read_jsonl(path)
        .into_iter()
        .map(|entry| entry["command"].clone())
        .collect()
}

#[cfg(unix)]
fn elem_ref(obs: &AppReply, index: u64) -> Value {
    obs.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["index"] == index)
        .unwrap()["ref"]
        .clone()
}

// The cases live in tests/*_tests.rs, included here so every test keeps its
// cua::engine::tests:: path.
include!("tests/fixtures_grants_pause_tests.rs");
include!("tests/approvals_refusals_tests.rs");
include!("tests/real_apps_stop_tests.rs");
include!("tests/cursor_sync_tests.rs");
include!("tests/cursor_phases_overlay_tests.rs");
include!("tests/capture_fence_tests.rs");
include!("tests/capture_stop_frame_tests.rs");
include!("tests/bind_session_lock_tests.rs");
include!("tests/overlay_lease_tests.rs");
include!("tests/live_cursor_frames_tests.rs");
include!("tests/live_frames_transport_tests.rs");
include!("tests/zoom_wait_takeover_tests.rs");
include!("tests/screen_capture_switch_tests.rs");
include!("tests/refusal_evidence_tests.rs");
include!("tests/readiness_redaction_tests.rs");
include!("tests/readiness_snapshot_tests.rs");
include!("tests/session_revival_batch_tests.rs");
include!("tests/recycle_press_key_batch_tests.rs");
include!("tests/cua_issues_tests.rs");
include!("tests/respawn_cap_tests.rs");
include!("tests/front_modal_tests.rs");
include!("tests/front_reply_tests.rs");
include!("tests/panel_return_tests.rs");
include!("tests/foreign_input_tests.rs");
include!("tests/escape_tap_tests.rs");
include!("tests/ax_privacy_tests.rs");
include!("tests/clipboard_owner_tests.rs");
include!("tests/hover_tests.rs");
include!("tests/window_yield_tests.rs");
include!("tests/secret_fill_tests.rs");
include!("tests/idle_reclaim_tests.rs");
include!("tests/live_retro_s2m1_tests.rs");
include!("tests/linux_bound_identity_tests.rs");
include!("tests/reliability_safety_tests.rs");
include!("tests/full_access_run_gate_tests.rs");
include!("tests/disable_teardown_tests.rs");
include!("tests/silent_freeze_tests.rs");
include!("tests/settle_tests.rs");
include!("tests/dropdown_select_tests.rs");
include!("tests/find_text_tests.rs");
include!("tests/closed_menu_tests.rs");
include!("tests/driver_features_tests.rs");
include!("tests/closed_window_tests.rs");
include!("tests/shot_points_tests.rs");
include!("tests/action_batch_tests.rs");
include!("tests/foreground_mark_tests.rs");
include!("tests/stage_placement_tests.rs");
include!("tests/final_frame_tests.rs");
include!("tests/hung_window_tests.rs");
include!("tests/driver_087_tests.rs");
include!("tests/self_ui_lease_tests.rs");
