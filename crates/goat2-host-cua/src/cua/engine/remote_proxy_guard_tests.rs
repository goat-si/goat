use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_contracts::{RunId, ThreadId};
use serde_json::json;

use super::*;
use crate::cua::approvals::AppAnswer;
use crate::screen::app_port::{AppBinding, AppCallCtx, AppEngine, AppLimits, AppMethod};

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
        "mmc",
        "control.exe",
        "/usr/bin/gnome-terminal",
    ] {
        assert!(
            is_remote_blocked_app(blocked),
            "expected remote app to be blocked: {blocked}"
        );
    }
    // The owner allows these on Windows, from the owner's other machines as well.
    for app in [
        "regedit",
        r"C:\Windows\System32\Taskmgr.exe",
        "systemsettings",
        "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
        "Microsoft.SecHealthUI_8wekyb3d8bbwe!SecHealthUI",
        "com.1password.1password",
    ] {
        assert_eq!(is_remote_blocked_app(app), !cfg!(windows), "{app}");
    }
    assert!(is_remote_blocked_app("si.goat.goat2"));
    // An allowed name in a folder does not open a blocked program.
    for app in [
        r"C:\1Password\cmd.exe",
        r"C:\Registry Editor\powershell.exe",
    ] {
        assert!(is_remote_blocked_app(app), "{app}");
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
        "get_guide",
        "page",
        "browser_navigate",
        "a_tool_of_tomorrow",
    ] {
        assert!(
            is_remote_blocked_tool(blocked_tool),
            "expected remote tool to be blocked: {blocked_tool}"
        );
    }

    for allowed_tool in [
        "click",
        "type_text",
        "get_window_state",
        "list_windows",
        "wait_for",
        "Hover",
    ] {
        assert!(
            !is_remote_blocked_tool(allowed_tool),
            "ordinary CUA tool should not be blocked: {allowed_tool}"
        );
    }
}

/// A frame window that now shows another app keeps no preview under the app it showed before.
#[tokio::test]
async fn binding_a_window_for_another_app_ends_the_old_previews() {
    let engine = CuaAppEngine::new(None, None, Arc::new(DummyDesk));
    let target =
        |thread: &str, window_id: u64, app: &str| crate::cua::live_frames::LiveTargetInfo {
            thread_id: ThreadId::new(thread),
            pid: 7000,
            window_id,
            app_id: app.into(),
            bundle_id: Some(app.into()),
            app_name: None,
            window_title: None,
            updated_at_ms: 0,
        };
    engine.record_live_target(target("t1", 10, "Calculator"));
    engine.record_live_target(target("t1", 20, "Calculator"));
    engine.record_live_target(target("t2", 10, "Settings"));
    engine.drop_live_targets_of_other_apps(7000, 10, "Settings");
    let map = engine.live_targets.lock().unwrap();
    let windows = |thread: &str| -> Vec<u64> {
        map[&ThreadId::new(thread)]
            .iter()
            .map(|t| t.window_id)
            .collect()
    };
    assert_eq!(windows("t1"), [20]);
    assert_eq!(windows("t2"), [10]);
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
