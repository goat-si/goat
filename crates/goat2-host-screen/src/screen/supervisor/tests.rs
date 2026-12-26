use super::*;
use serde_json::json;

#[cfg(unix)]
fn write_script(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    // Like goat2-engine-acp/tests/support/script.rs: only cp opens the executable for
    // writing, so a concurrent fork in this test process cannot inherit that descriptor.
    let source = path.with_extension("src");
    std::fs::write(&source, body).unwrap();
    let status = std::process::Command::new("cp")
        .arg(source)
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn text_busy_spawn_is_retried_but_other_errors_are_not() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let scratch = std::env::home_dir()
        .expect("home dir")
        .join(".cache/goat2/scratch/screen_run_1c");
    std::fs::create_dir_all(&scratch).unwrap();
    let dir = tempfile::tempdir_in(scratch).unwrap();
    let script = dir.path().join("busy");
    write_script(&script, "#!/bin/sh\nexit 0\n");
    let writer = std::fs::OpenOptions::new()
        .write(true)
        .open(&script)
        .unwrap();
    let error = std::process::Command::new(&script).spawn().unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY));
    let attempted = Arc::new(Notify::new());
    let signal = attempted.clone();
    let task = tokio::spawn(async move {
        let mut command = tokio::process::Command::new(script);
        let mut child = super::super::child::spawn_retry(|| {
            let result = command.spawn();
            signal.notify_one();
            result
        })
        .await
        .unwrap();
        assert!(child.wait().await.unwrap().success());
    });
    tokio::time::timeout(Duration::from_secs(10), attempted.notified())
        .await
        .unwrap();
    drop(writer);
    task.await.unwrap();
    let count = AtomicUsize::new(0);
    let error = super::super::child::spawn_retry::<()>(|| {
        count.fetch_add(1, Ordering::Relaxed);
        Err(std::io::Error::from_raw_os_error(libc::ENOENT))
    })
    .await
    .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ENOENT));
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn text_busy_retries_are_bounded() {
    let mut attempts = 0;
    let error = super::super::child::spawn_retry::<()>(|| {
        attempts += 1;
        Err(std::io::Error::from_raw_os_error(libc::ETXTBSY))
    })
    .await
    .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY));
    assert_eq!(attempts, 11);
}

fn path() -> PathBuf {
    crate::screen::test_support::ensure_helper()
}
#[tokio::test]
async fn installed_app_engine_receives_calls() {
    use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
    let app = Arc::new(FakeApp::new());
    app.reply(
        AppMethod::ListApps,
        json!({"apps": [{"pid":42}]}),
        Effect::NotSent,
    );
    let s = Supervisor::with_app_engine(path(), Some(app.clone()));
    let result = cell(&s, "t", "a", "return await screen.list_apps()", false).await;
    assert_eq!(result.frame["value"], json!({"apps":[{"pid":42}]}));
    assert_eq!(app.calls().len(), 1);
    let deadline = app.calls()[0].ctx.deadline;
    assert!(deadline > tokio::time::Instant::now());
    assert!(deadline <= tokio::time::Instant::now() + Duration::from_secs(60));
}
#[tokio::test]
async fn app_value_with_v_field_is_not_treated_as_a_wire_envelope() {
    use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
    let app = Arc::new(FakeApp::new());
    app.reply(
        AppMethod::ListApps,
        json!({"v":"actual value","other":1}),
        Effect::NotSent,
    );
    let s = Supervisor::with_app_engine(path(), Some(app));
    let result = cell(&s, "t", "a", "return await screen.list_apps()", false).await;
    assert_eq!(result.frame["value"], json!({"v":"actual value","other":1}));
}
#[tokio::test]
async fn not_ready_is_actionable_and_never_calls_engine() {
    use crate::screen::app_port::fake::FakeApp;
    let app = Arc::new(FakeApp::new());
    app.set_not_ready("permission_missing", "Enable access.");
    let s = Supervisor::with_app_engine(path(), Some(app.clone()));
    let result = cell(&s, "t", "a", "try { return await screen.list_apps() } catch(e) { return ({code:e.code, nextStep:e.nextStep, nothingSent:e.nothingSent}) }", false).await;
    assert_eq!(
        result.frame["value"],
        json!({"code":"permission_missing","nextStep":"Enable access.","nothingSent":true})
    );
    assert!(app.calls().is_empty());
}
#[tokio::test]
async fn mixed_app_and_tab_calls_keep_order() {
    use crate::screen::app_port::{AppMethod, fake::FakeApp};
    let app = Arc::new(FakeApp::new());
    let s = Supervisor::with_app_engine(path(), Some(app.clone())).with_browser_policy(Arc::new(
        crate::screen::browser_policy::AllowAllBrowserPolicy,
    ));
    let result = cell(&s,"t","a", "await screen.list_apps(); let code; try { await screen.listTabs() } catch(e) { code=e.code } await screen.list_windows(); return code",false).await;
    assert_eq!(result.frame["value"], "browser_unavailable");
    assert_eq!(
        app.calls()
            .iter()
            .map(|call| call.method)
            .collect::<Vec<_>>(),
        vec![AppMethod::ListApps, AppMethod::ListWindows]
    );
}
#[tokio::test]
async fn app_binding_is_host_owned_and_reaches_engine() {
    use crate::screen::app_port::{AppBinding, AppMethod, Effect, fake::FakeApp};
    let app = Arc::new(FakeApp::new());
    app.reply(
        AppMethod::BindApp,
        json!({"pid":42,"windowId":7}),
        Effect::NotSent,
    );
    let s = Supervisor::with_app_engine(path(), Some(app.clone()));
    let result = cell(
        &s,
        "t",
        "a",
        "const a=await screen.app({window_id:7}); await a.bringToFront(); screen.debug=true; await a.getWindowState({baseObservationId:'obs',delivery:'background'}); return 'ok'",
        false,
    )
    .await;
    assert_eq!(result.frame["value"], "ok", "{}", result.frame);
    assert_eq!(
        app.calls()[1].ctx.binding,
        Some(AppBinding {
            pid: 42,
            window_id: 7
        })
    );
    assert!(app.calls()[1].args.get("targetRef").is_none());
    assert_eq!(
        app.calls()[2].args,
        json!({"baseObservationId":"obs","delivery":"background"})
    );
}
/// Antigravity run on Nightly 3e6d0dcfa68e: `app.waitFor` on an app target answered "screen
/// targets are not connected yet". It now reaches the app engine as WaitFor (the targetRef stays
/// host-side) and the cell reads `met` from the engine's reply.
#[tokio::test]
async fn app_wait_for_reaches_the_engine_and_returns_met() {
    use crate::screen::app_port::{AppBinding, AppMethod, Effect, fake::FakeApp};
    let app = Arc::new(FakeApp::new());
    app.reply(
        AppMethod::BindApp,
        json!({"pid":42,"windowId":7}),
        Effect::NotSent,
    );
    app.reply(
        AppMethod::WaitFor,
        json!({"met":true,"status":"satisfied"}),
        Effect::NotSent,
    );
    let s = Supervisor::with_app_engine(path(), Some(app.clone()));
    let result = cell(
        &s,
        "t",
        "a",
        "const a=await screen.app({window_id:7}); const w=await a.waitFor({role:'AXButton',name:'OK'},1500); return [w.met,w.status]",
        false,
    )
    .await;
    assert_eq!(
        result.frame["value"],
        json!([true, "satisfied"]),
        "{}",
        result.frame
    );
    let calls = app.calls();
    assert_eq!(calls[1].method, AppMethod::WaitFor);
    assert_eq!(
        calls[1].ctx.binding,
        Some(AppBinding {
            pid: 42,
            window_id: 7
        })
    );
    assert_eq!(
        calls[1].args,
        json!({"role":"AXButton","name":"OK","timeoutMs":1500})
    );
}

#[test]
fn a_cells_action_label_names_what_its_calls_did() {
    use super::super::{app_port::AppMethod, tabs::TabMethod};
    use goat2_contracts::ScreenCellActionKind as K;
    let label = |tabs: &[TabMethod], apps: &[AppMethod]| {
        let mut actions = super::CellActions::default();
        tabs.iter().for_each(|m| actions.note_tab(*m));
        apps.iter().for_each(|m| actions.note_app(*m));
        actions.kind()
    };
    assert_eq!(label(&[], &[]), K::Observe);
    // The Dev smoke's cell: open a tab, read its title, close it.
    assert_eq!(
        label(
            &[TabMethod::Open, TabMethod::Observe, TabMethod::Close],
            &[]
        ),
        K::Open
    );
    assert_eq!(
        label(&[], &[AppMethod::BindApp, AppMethod::Screenshot]),
        K::Observe
    );
    assert_eq!(label(&[], &[AppMethod::LaunchApp]), K::Launch);
    assert_eq!(
        label(&[], &[AppMethod::BindApp, AppMethod::Click]),
        K::Input
    );
    assert_eq!(label(&[TabMethod::Back], &[]), K::Input);
    assert_eq!(label(&[TabMethod::Open], &[AppMethod::TypeText]), K::Mixed);
}

#[test]
fn cell_actions_tracks_steps_counts_and_strict_target_labels() {
    use super::super::{app_port::AppMethod, tabs::TabMethod};
    let mut actions = super::CellActions::default();
    for _ in 0..20 {
        actions.note_tab(TabMethod::Observe);
    }
    assert_eq!(actions.action_count, 20);
    assert_eq!(actions.steps.len(), 16);
    assert!(actions.steps.iter().all(|s| s == "observe"));

    actions.note_app(AppMethod::Click);
    assert_eq!(actions.action_count, 21);
    assert_eq!(actions.steps.len(), 16);

    // Tab URLs collapse subdomains/tokens to registrable domain, map localhost -> "localhost",
    // map raw IPs -> "web page", and ignore non-HTTP schemes (GOAT 1 siteSubject parity).
    actions.note_tab_url(
        "https://user:secret@preview-token-123.user.example.com:8443/private/path?token=abc#h",
        None,
        None,
    );
    actions.note_tab_url("http://docs.example.com/other", None, None);
    actions.note_tab_url("http://127.0.0.1:3000/secret", None, None);
    actions.note_tab_url("https://192.168.1.50/admin", None, None);
    actions.note_tab_url("file:///etc/passwd", None, None);
    actions.note_tab_url("javascript:alert(1)", None, None);
    actions.note_tab_url("data:text/html,hi", None, None);
    assert_eq!(actions.targets.len(), 3);
    assert_eq!(actions.targets[0].kind, "tab");
    assert_eq!(actions.targets[0].label, "example.com");
    assert_eq!(actions.targets[0].bundle_id, None);
    assert_eq!(actions.targets[0].tab_id, None);
    assert_eq!(actions.targets[1].label, "localhost");
    assert_eq!(actions.targets[2].label, "web page");

    // App targets require a real human app name (<= 40 chars, never falling back to bundleId).
    actions.note_app_target(None, Some("com.apple.TextEdit"));
    assert_eq!(actions.targets.len(), 3);
    let long_name = "A".repeat(60);
    actions.note_app_target(Some(&long_name), Some("com.apple.Long"));
    assert_eq!(actions.targets.len(), 4);
    assert_eq!(actions.targets[3].kind, "app");
    assert_eq!(actions.targets[3].label.chars().count(), 40);
    assert_eq!(
        actions.targets[3].bundle_id.as_deref(),
        Some("com.apple.Long")
    );
    assert_eq!(actions.targets[3].tab_id, None);
}

#[test]
fn note_tab_url_attaches_clean_tab_id_and_updates_same_tab_in_place() {
    let mut actions = super::CellActions::default();
    let runtime_id = r#"["goat2-local","thread-1",null,"tab-uuid-1"]"#;
    let h1 = "1".repeat(64);
    let h2 = "2".repeat(64);
    actions.note_tab_url("https://example.com/", Some(runtime_id), Some(h1.clone()));
    assert_eq!(actions.targets[0].icon_hash.as_deref(), Some(h1.as_str()));
    // Same-origin follow-up without icon keeps existing hash.
    actions.note_tab_url("https://example.com/settings", Some("tab-uuid-1"), None);
    assert_eq!(actions.targets[0].icon_hash.as_deref(), Some(h1.as_str()));
    // Subdomain change clears stale hash unless a matching icon arrived.
    actions.note_tab_url("https://sub.example.com/", Some("tab-uuid-1"), None);
    assert_eq!(actions.targets[0].icon_hash, None);
    actions.note_tab_url(
        "https://www.naver.com/search",
        Some("tab-uuid-1"),
        Some(h2.clone()),
    );
    actions.note_tab_url("https://docs.example.com/", Some("tab-uuid-2"), None);
    assert_eq!(actions.targets.len(), 2);
    assert_eq!(actions.targets[0].label, "naver.com");
    assert_eq!(actions.targets[0].tab_id.as_deref(), Some("tab-uuid-1"));
    assert_eq!(actions.targets[0].icon_hash.as_deref(), Some(h2.as_str()));
    assert_eq!(actions.targets[1].label, "example.com");
    assert_eq!(actions.targets[1].tab_id.as_deref(), Some("tab-uuid-2"));
}

#[test]
fn clean_tab_id_preserves_managed_popup_suffix_and_rejects_malformed_suffixes() {
    let popup_runtime_id = r#"["goat2-local","thr_1",null,"uuid-1"]:popup:3"#;
    assert_eq!(
        super::clean_tab_id(Some(popup_runtime_id)).as_deref(),
        Some("uuid-1:popup:3")
    );
    assert_eq!(
        super::clean_tab_id(Some(
            r#"["goat2-local","thr_1","epoch-2","uuid-2"]:popup:12"#
        ))
        .as_deref(),
        Some("uuid-2:popup:12")
    );
    for malformed in [
        r#"["goat2-local","thr_1",null,"uuid-1"]:popup:"#,
        r#"["goat2-local","thr_1",null,"uuid-1"]:popup:abc"#,
        r#"["goat2-local","thr_1",null,"uuid-1"]:popup:3:extra"#,
        r#"["goat2-local","thr_1",null,"uuid-1"]:other:3"#,
        r#"["goat2-local","thr_1",null,"uuid-1"]:popup:1:popup:2"#,
        r#"["goat2-local","thr_1",null,"uuid-1:popup:1"]:popup:2"#,
        "uuid-1:popup:1:popup:2",
    ] {
        assert_eq!(
            super::clean_tab_id(Some(malformed)),
            None,
            "expected malformed popup id to be rejected: {malformed}"
        );
    }

    let mut actions = super::CellActions::default();
    actions.note_tab_url("https://www.kakao.com/login", Some(popup_runtime_id), None);
    assert_eq!(actions.targets.len(), 1);
    assert_eq!(actions.targets[0].kind, "tab");
    assert_eq!(actions.targets[0].label, "kakao.com");
    assert_eq!(actions.targets[0].tab_id.as_deref(), Some("uuid-1:popup:3"));
}

#[tokio::test]
async fn app_error_receipts_and_landed_calls_are_conservative() {
    use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
    let app = Arc::new(FakeApp::new());
    for effect in [Effect::NotSent, Effect::Started, Effect::Unknown] {
        app.fail(AppMethod::ListApps, "failed", effect);
    }
    let s = Supervisor::with_app_engine(path(), Some(app));
    let result = cell(&s,"t","a", "const out=[]; for(let i=0;i<3;i++) { try { await screen.list_apps() } catch(e) { out.push(e.nothingSent) } } return out",false).await;
    assert_eq!(result.frame["value"], json!([true, false, false]));
    assert_eq!(result.possibly_landed_call_ids, vec![2, 3]);
}
fn request<'a>(id: &'a str, code: &'a str, reset: bool) -> CellRequest<'a> {
    CellRequest {
        brain_deadline: None,
        binding_hints: crate::screen::ScreenBindingHints::empty(),
        upload_roots: &[],
        run_id: "run",
        turn_id: "turn",
        cell_id: id,
        code,
        reset,
        limits: json!({}),
        wall_ms: 60_000,
        mode: super::super::goat_port::CellMode::Screen,
        code_ctx: None,
    }
}
async fn cell(s: &Supervisor, thread: &str, id: &str, code: &str, reset: bool) -> CellResult {
    s.run(s.admit(thread).unwrap(), request(id, code, reset))
        .await
        .unwrap()
}

#[tokio::test]
async fn reuses_resets_and_expires_once() {
    let s = Supervisor::with_idle(path(), Duration::from_millis(100));
    cell(&s, "t", "a", "return screen.state.a=5", false).await;
    assert_eq!(
        cell(&s, "t", "b", "return screen.state.a", false)
            .await
            .frame["value"],
        5
    );
    let reset = cell(&s, "t", "c", "return screen.state.a", true).await;
    assert!(reset.frame.get("value").is_none());
    cell(&s, "t", "d", "return screen.state.a=7", false).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if s.threads.lock().unwrap()["t"].state.lock().unwrap().lost {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let result = cell(&s, "t", "e", "return screen.state.a", false).await;
    assert!(result.context_reset);
    assert!(result.frame.get("value").is_none());
    assert!(!cell(&s, "t", "f", "return 1", false).await.context_reset);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if s.threads.lock().unwrap()["t"].state.lock().unwrap().lost {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(!cell(&s, "t", "g", "return 1", true).await.context_reset);
    assert!(!cell(&s, "t", "h", "return 1", false).await.context_reset);
}

#[tokio::test]
async fn cancellation_drops_waiter_and_kills_running_child() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::screen::app_port::{
        AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
    };

    // Block each running cell on an awaited host call rather than a synchronous
    // `while(true) {}` spin loop: `goat2-screen-cell` intentionally enforces
    // `SYNC_CPU_SLICE` (60 ms thread CPU) on synchronous JS, which races with
    // spawning `next` under CPU load, whereas an awaited host call disarms the
    // sync CPU slice while keeping the child process genuinely in-flight.
    struct BlockingApp {
        entered: AtomicUsize,
        entered_notify: Notify,
    }

    #[async_trait::async_trait]
    impl AppEngine for BlockingApp {
        async fn readiness(&self, _thread: &goat2_contracts::ThreadId) -> AppReadiness {
            AppReadiness::Ready
        }

        async fn call(
            &self,
            _ctx: AppCallCtx,
            _method: AppMethod,
            _args: Value,
        ) -> Result<AppReply, AppError> {
            self.entered.fetch_add(1, Ordering::SeqCst);
            self.entered_notify.notify_waiters();
            std::future::pending().await
        }
    }

    let blocking_app = Arc::new(BlockingApp {
        entered: AtomicUsize::new(0),
        entered_notify: Notify::new(),
    });
    let s = Arc::new(
        Supervisor::with_app_engine(path(), Some(blocking_app.clone()))
            .with_single_screen_exclusion(false),
    );
    // Boot each child before testing the running-cell cancellation.
    for thread in ["a", "b", "c", "d"] {
        cell(&s, thread, "ready", "1", false).await;
    }
    let mut handles = Vec::new();
    for thread in ["a", "b", "c", "d"] {
        let ticket = s.admit(thread).unwrap();
        let s = s.clone();
        handles.push(tokio::spawn(async move {
            s.run(
                ticket,
                request("blocked", "await screen.list_apps()", false),
            )
            .await
        }));
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let notified = blocking_app.entered_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if blocking_app.entered.load(Ordering::SeqCst) == 4 {
                break;
            }
            notified.await;
        }
    })
    .await
    .unwrap();
    assert_eq!(s.slots.available_permits(), 0);
    assert!(["a", "b", "c", "d"].iter().all(|id| {
        s.threads.lock().unwrap()[*id]
            .state
            .lock()
            .unwrap()
            .child
            .is_none()
    }));
    assert!(matches!(s.admit("a"), Err(SupervisorError::PendingLimit)));
    let ticket = s.admit("waiting").unwrap();
    let s2 = s.clone();
    let waiting = tokio::spawn(async move {
        s2.run(
            ticket,
            request("waiting", "return screen.state.ran=true", false),
        )
        .await
    });
    s.cancel("waiting");
    assert!(matches!(
        waiting.await.unwrap(),
        Err(SupervisorError::Stopped)
    ));
    let mut next = Box::pin(s.run(s.admit("next").unwrap(), request("next", "return 2", false)));
    assert!(futures_util::poll!(next.as_mut()).is_pending());
    s.cancel("a");
    let completed = tokio::time::timeout(Duration::from_secs(10), next)
        .await
        .unwrap()
        .unwrap();
    assert!(completed.waited);
    assert_eq!(completed.frame["value"], 2);
    for thread in ["b", "c", "d"] {
        s.cancel(thread);
    }
    for (idx, handle) in handles.into_iter().enumerate() {
        let res = handle.await.unwrap();
        match res {
            Err(SupervisorError::Stopped) => {}
            Ok(cell) => panic!(
                "expected Err(SupervisorError::Stopped) for handle[{idx}], got Ok(frame={}, poisoned={})",
                cell.frame, cell.poisoned
            ),
            Err(err) => {
                panic!("expected Err(SupervisorError::Stopped) for handle[{idx}], got Err({err:?})")
            }
        }
    }
    assert!(
        cell(&s, "waiting", "after", "return screen.state.ran", false)
            .await
            .frame
            .get("value")
            .is_none()
    );
    assert!(
        cell(&s, "a", "after", "return 1", false)
            .await
            .context_reset
    );
    assert!(
        !cell(&s, "a", "after2", "return 1", false)
            .await
            .context_reset
    );
}

#[tokio::test]
async fn queued_cell_gets_its_full_wall_budget() {
    let s = Supervisor::new(path());
    cell(&s, "queued", "ready", "return 1", false).await;
    let mut permits = Vec::new();
    for _ in 0..CAPACITY {
        permits.push(s.slots.clone().acquire_owned().await.unwrap());
    }
    let mut req = request("queued", "return 42", false);
    req.wall_ms = 200;
    let mut waiting = Box::pin(s.run(s.admit("queued").unwrap(), req));
    assert!(futures_util::poll!(waiting.as_mut()).is_pending());
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(permits.pop());
    let result = waiting.await.unwrap();
    assert!(result.waited);
    assert_eq!(result.frame["status"], "completed");
    assert_eq!(result.frame["value"], 42);
}

#[tokio::test]
async fn capacity_waits_in_fifo_order_and_reports_waiting() {
    let s = Supervisor::new(path());
    let mut permits = Vec::new();
    for _ in 0..4 {
        permits.push(s.slots.clone().acquire_owned().await.unwrap());
    }
    let mut first = Box::pin(s.run(
        s.admit("first").unwrap(),
        request("first", "return 1", false),
    ));
    let mut second = Box::pin(s.run(
        s.admit("second").unwrap(),
        request("second", "return 2", false),
    ));
    // Poll in the reverse of admission order: admission defines FIFO.
    assert!(futures_util::poll!(second.as_mut()).is_pending());
    assert!(futures_util::poll!(first.as_mut()).is_pending());
    drop(permits.pop());
    let result = tokio::select! { biased;
        _ = &mut second => panic!("second waiter passed the first"),
        result = &mut first => result.unwrap(),
    };
    assert!(result.waited);
    assert_eq!(result.frame["value"], 1);
    let result = second.await.unwrap();
    assert!(result.waited);
    assert_eq!(result.frame["value"], 2);
}

#[tokio::test]
async fn child_expires_even_while_its_next_cell_waits() {
    let s = Supervisor::with_idle(path(), Duration::from_millis(100));
    cell(&s, "t", "first", "return screen.state.a=1", false).await;
    let mut permits = Vec::new();
    for _ in 0..4 {
        permits.push(s.slots.clone().acquire_owned().await.unwrap());
    }
    let mut waiting = Box::pin(s.run(s.admit("t").unwrap(), request("waiting", "return 1", false)));
    assert!(futures_util::poll!(waiting.as_mut()).is_pending());
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if s.threads.lock().unwrap()["t"].state.lock().unwrap().lost {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    s.cancel("t");
    assert!(matches!(waiting.await, Err(SupervisorError::Stopped)));
    drop(permits);
    assert!(
        cell(&s, "t", "after", "return 1", false)
            .await
            .context_reset
    );
}

#[tokio::test]
async fn live_child_cap_evicts_oldest_and_drop_releases_threads() {
    let s = Supervisor::new(path());
    for thread in ["a", "b", "c", "d", "e"] {
        cell(&s, thread, "first", "screen.state.saved=1", false).await;
        assert!(CAPACITY - s.live_slots.available_permits() <= 4);
    }
    assert!(s.threads.lock().unwrap()["a"].state.lock().unwrap().lost);
    assert!(
        cell(&s, "a", "again", "return screen.state.saved", false)
            .await
            .context_reset
    );
    let weak = Arc::downgrade(&s.threads.lock().unwrap()["a"]);
    drop(s);
    assert!(
        weak.upgrade().is_none(),
        "idle timers must not retain the child owner"
    );
}

#[tokio::test]
async fn admission_with_slot_preserves_its_child_during_eviction() {
    let s = Supervisor::new(path());
    for thread in ["a", "b", "c", "d"] {
        cell(&s, thread, "first", "screen.state.saved=1", false).await;
    }
    let a = s.admit("a").unwrap();
    cell(&s, "e", "new", "return 1", false).await;
    let result = s
        .run(a, request("again", "return screen.state.saved", false))
        .await
        .unwrap();
    assert_eq!(result.frame["value"], 1);
    assert!(!result.context_reset);
    assert!(s.threads.lock().unwrap()["b"].state.lock().unwrap().lost);
}

#[tokio::test]
async fn eviction_selects_another_child_after_oldest_is_taken() {
    let s = Arc::new(Supervisor::new(path()));
    cell(&s, "a", "a", "return 1", false).await;
    cell(&s, "b", "b", "return 1", false).await;
    let a = s.threads.lock().unwrap()["a"].clone();
    let (mut running, mut evicted) = {
        let mut a_state = a.state.lock().unwrap();
        let supervisor = s.clone();
        let scan = std::thread::spawn(move || supervisor.evict_idle());
        let deadline = Instant::now() + Duration::from_secs(10);
        while s.threads.try_lock().is_ok() {
            assert!(Instant::now() < deadline, "eviction did not enter its scan");
            std::thread::yield_now();
        }
        let running = a_state.child.take().unwrap();
        drop(a_state);
        (running, scan.join().unwrap().expect("b remains evictable"))
    };
    assert!(s.threads.lock().unwrap()["b"].state.lock().unwrap().lost);
    running.kill().await;
    evicted.kill().await;
}

#[tokio::test]
async fn ephemeral_repl_sessions_are_pruned_from_threads_after_eviction_and_idle() {
    let s = Supervisor::with_idle(path(), Duration::from_millis(80));
    for i in 0..50 {
        let key = format!("repl-session:repl-{i:03}");
        let res = cell(&s, &key, "cell", "return 1", false).await;
        assert_eq!(res.frame["value"], 1);
    }
    let after_runs = s.threads.lock().unwrap().len();
    assert!(
        after_runs <= CAPACITY,
        "ephemeral repl-session:* entries must be bounded by CAPACITY ({CAPACITY}), got {after_runs}"
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if s.threads.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("ephemeral repl-session:* entries must be pruned to 0 after idle expiry");
}

#[cfg(unix)]
#[tokio::test]
async fn cancelled_or_dropped_stalled_startup_is_reaped() {
    let scratch = std::env::home_dir()
        .expect("home dir")
        .join(".cache/goat2/scratch/screen_run_1c");
    std::fs::create_dir_all(&scratch).unwrap();
    let dir = tempfile::tempdir_in(scratch).unwrap();
    let script = dir.path().join("stalled-child");
    let marker = dir.path().join("stalled-child.pid");
    write_script(
        &script,
        "#!/bin/sh\nprintf '%s' \"$$\" > \"$0.pid\"\nexec sleep 60\n",
    );
    let s = Arc::new(Supervisor::new(script));
    for abort in [false, true] {
        let ticket = s.admit("t").unwrap();
        let owner = s.clone();
        let mut task =
            tokio::spawn(
                async move { owner.run(ticket, request("test", "return 1", false)).await },
            );
        // The fake proves it has started before the cancellation deadline is armed.
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                if marker.exists() { break; }
                tokio::select! {
                    result = &mut task => panic!("fake child ended before marker: {}", match result {
                        Ok(Err(error)) => error.to_string(),
                        Ok(Ok(_)) => "unexpected successful cell".to_owned(),
                        Err(error) => error.to_string(),
                    }),
                    _ = tokio::time::sleep(Duration::from_millis(25)) => {},
                }
            }
        })
        .await
        .expect("fake child did not start within 60 seconds");
        if abort {
            task.abort();
            let _ = task.await;
        } else {
            s.cancel("t");
            assert!(matches!(task.await.unwrap(), Err(SupervisorError::Stopped)));
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while s.live_slots.available_permits() != CAPACITY {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("cancelled startup must kill and reap the child");
        std::fs::remove_file(&marker).unwrap();
    }
}

#[tokio::test]
async fn deadline_marks_poisoned_reports_last_good_cell_and_restarts_next_cell() {
    let s = Supervisor::new(path());
    let ok = cell(
        &s,
        "t_poison",
        "good_cell",
        "return screen.state.x = 1",
        false,
    )
    .await;
    assert!(!ok.poisoned);
    assert_eq!(ok.state_restored_to, None);

    let mut req = request("bad_cell", "while(true) {}", false);
    req.wall_ms = 250;
    let dead = s.run(s.admit("t_poison").unwrap(), req).await.unwrap();
    assert_eq!(dead.frame["status"], "deadline");
    assert!(dead.poisoned);
    assert_eq!(dead.state_restored_to.as_deref(), Some("good_cell"));

    // Next cell auto-restarts cleanly with context_reset = true.
    let next = cell(&s, "t_poison", "recovered", "return screen.state.x", false).await;
    assert!(next.context_reset);
    assert!(!next.poisoned);
    assert!(next.frame.get("value").is_none());
}

#[tokio::test]
async fn screen_cursor_state_set_enabled_invalid_args_and_host_ceiling() {
    use crate::cursor::{ScreenCursorPhases, ScreenTargetKind, ScreenTargetRef};
    use crate::screen::app_port::fake::FakeApp;
    use goat2_contracts::{AgentCursorPoint, ThreadId};

    let app = Arc::new(FakeApp::new());
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let phases = ScreenCursorPhases::new(move |ev| {
        sink.lock().unwrap().push(ev);
    });
    let s = Supervisor::with_app_engine(path(), Some(app.clone()))
        .with_cursor_phases(Some(phases.clone()));

    // 1. Initial state: enabled=true, visible=false (no live pointed target yet).
    let initial = cell(&s, "t", "c1", "return await screen.cursor.state()", false).await;
    assert_eq!(
        initial.frame["value"],
        json!({"enabled": true, "visible": false}),
        "{}",
        initial.frame
    );

    // 2. Make a live pointed target in this run -> visible becomes true.
    let target = ScreenTargetRef {
        thread_id: ThreadId::new("t"),
        id: "target-1".into(),
        kind: ScreenTargetKind::App,
        environment_id: "t".into(),
        run_id: "run".into(),
        turn_id: "turn".into(),
        generation: 1,
    };
    let _guard = phases.track(&target, "c1-1".into());
    phases.pointed(&target, AgentCursorPoint { fx: 0.5, fy: 0.5 }, true);

    let shown = cell(
        &s,
        "t",
        "c2",
        "const st = await screen.cursor.state(); return { st, frozen: Object.isFrozen(st) }",
        false,
    )
    .await;
    assert_eq!(
        shown.frame["value"],
        json!({"st": {"enabled": true, "visible": true}, "frozen": true}),
        "{}",
        shown.frame
    );

    // 3. setEnabled(false) disables overlay for this run and updates engine + phases.
    let disabled = cell(
        &s,
        "t",
        "c3",
        "const a = await screen.cursor.setEnabled(false); const b = await screen.cursor.state(); return { a, b }",
        false,
    )
    .await;
    assert_eq!(
        disabled.frame["value"],
        json!({
            "a": {"enabled": false, "visible": false},
            "b": {"enabled": false, "visible": false},
        }),
        "{}",
        disabled.frame
    );
    assert!(!app.agent_cursor_enabled());
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.overlay_only && !e.overlay_enabled)
    );

    // 4. setEnabled(true) re-enables while host ceiling permits, and finish_run clears any
    //    per-run disable so later runs never stay stuck with the native cursor off.
    let _ = cell(
        &s,
        "t",
        "c4a",
        "return await screen.cursor.setEnabled(false)",
        false,
    )
    .await;
    assert!(!phases.native_overlay_enabled());
    phases.finish_run("run");
    assert!(phases.native_overlay_enabled());
    let _ = s
        .set_agent_cursor_enabled(phases.native_overlay_enabled())
        .await;
    assert!(app.agent_cursor_enabled());

    // Re-track a fresh target for the remaining checks.
    let _guard2 = phases.track(&target, "c4-1".into());
    phases.pointed(&target, AgentCursorPoint { fx: 0.5, fy: 0.5 }, true);
    let reenabled = cell(
        &s,
        "t",
        "c4",
        "return await screen.cursor.setEnabled(true)",
        false,
    )
    .await;
    assert_eq!(
        reenabled.frame["value"],
        json!({"enabled": true, "visible": true}),
        "{}",
        reenabled.frame
    );
    assert!(app.agent_cursor_enabled());

    // 5. Host ceiling enforcement: when showAgentCursor=false, setEnabled(true) cannot enable above ceiling.
    app.set_host_cursor_allowed(false);
    let capped = cell(
        &s,
        "t",
        "c5",
        "const a = await screen.cursor.setEnabled(true); const b = await screen.cursor.state(); return { a, b }",
        false,
    )
    .await;
    assert_eq!(
        capped.frame["value"],
        json!({
            "a": {"enabled": false, "visible": false},
            "b": {"enabled": false, "visible": false},
        }),
        "{}",
        capped.frame
    );

    // 6. Invalid arguments throw ScreenError('invalid_argument', ..., true) with nothing sent.
    let invalid = cell(
        &s,
        "t",
        "c6",
        r#"
            const results = [];
            for (const fn of [
                () => screen.cursor.setEnabled('yes'),
                () => screen.cursor.setEnabled(1),
                () => screen.cursor.setEnabled(null),
                () => screen.cursor.setEnabled({ enabled: true, theme: 'custom' }),
                () => screen.cursor.state({ extra: 1 }),
            ]) {
                try { await fn(); results.push(false); }
                catch (e) { results.push(e.code === 'invalid_argument' && e.nothingSent === true); }
            }
            return results;
            "#,
        false,
    )
    .await;
    assert_eq!(
        invalid.frame["value"],
        json!([true, true, true, true, true]),
        "{}",
        invalid.frame
    );
    assert!(invalid.possibly_landed_call_ids.is_empty());
}

#[tokio::test]
async fn screen_cursor_multi_run_collision_returns_honest_enabled_and_restores_on_finish() {
    use crate::cursor::{ScreenCursorPhases, ScreenTargetKind, ScreenTargetRef};
    use crate::screen::app_port::fake::FakeApp;
    use goat2_contracts::{AgentCursorPoint, ThreadId};

    let app = Arc::new(FakeApp::new());
    let phases = ScreenCursorPhases::new(|_| {});
    let s = Supervisor::with_app_engine(path(), Some(app.clone()))
        .with_cursor_phases(Some(phases.clone()));

    let run_cell = |thread: &str, run_id: &str, id: &str, code: &str| {
        let s = &s;
        let thread = thread.to_owned();
        let run_id = run_id.to_owned();
        let id = id.to_owned();
        let code = code.to_owned();
        async move {
            let mut req = request(&id, &code, false);
            req.run_id = &run_id;
            s.run(s.admit(&thread).unwrap(), req).await.unwrap()
        }
    };

    let target_a = ScreenTargetRef {
        thread_id: ThreadId::new("t-a"),
        id: "win-a".into(),
        kind: ScreenTargetKind::App,
        environment_id: "t-a".into(),
        run_id: "run-a".into(),
        turn_id: "turn".into(),
        generation: 1,
    };
    let target_b = ScreenTargetRef {
        thread_id: ThreadId::new("t-b"),
        id: "win-b".into(),
        kind: ScreenTargetKind::App,
        environment_id: "t-b".into(),
        run_id: "run-b".into(),
        turn_id: "turn".into(),
        generation: 1,
    };
    let _ga = phases.track(&target_a, "a-1".into());
    let _gb = phases.track(&target_b, "b-1".into());
    phases.pointed(&target_a, AgentCursorPoint { fx: 0.25, fy: 0.25 }, true);
    phases.pointed(&target_b, AgentCursorPoint { fx: 0.75, fy: 0.75 }, true);

    // Run A disables the shared native cursor overlay.
    let a_off = run_cell(
        "t-a",
        "run-a",
        "a1",
        "return await screen.cursor.setEnabled(false)",
    )
    .await;
    assert_eq!(
        a_off.frame["value"],
        json!({"enabled": false, "visible": false}),
        "{}",
        a_off.frame
    );
    assert!(!phases.native_overlay_enabled());
    assert!(!app.agent_cursor_enabled());

    // Run B requests setEnabled(true) and checks state(): overlay MUST remain disabled while
    // Run A suppresses it, and Run B MUST receive honest { enabled: false, visible: false }.
    let b_blocked = run_cell(
        "t-b",
        "run-b",
        "b1",
        "const setRes = await screen.cursor.setEnabled(true); const stateRes = await screen.cursor.state(); return { setRes, stateRes }",
    )
    .await;
    assert_eq!(
        b_blocked.frame["value"],
        json!({
            "setRes": {"enabled": false, "visible": false},
            "stateRes": {"enabled": false, "visible": false},
        }),
        "{}",
        b_blocked.frame
    );
    assert!(!phases.native_overlay_enabled());
    assert!(
        !app.agent_cursor_enabled(),
        "Run B must not overwrite Run A's native overlay disable"
    );

    // Once Run A finishes, the shared overlay restores cleanly and Run B sees enabled=true.
    phases.finish_run("run-a");
    assert!(phases.native_overlay_enabled());
    let restored = s
        .set_agent_cursor_enabled(phases.native_overlay_enabled())
        .await;
    assert!(restored);
    assert!(app.agent_cursor_enabled());

    let b_restored = run_cell(
        "t-b",
        "run-b",
        "b2",
        "const stateRes = await screen.cursor.state(); const setRes = await screen.cursor.setEnabled(true); return { stateRes, setRes }",
    )
    .await;
    assert_eq!(
        b_restored.frame["value"],
        json!({
            "stateRes": {"enabled": true, "visible": true},
            "setRes": {"enabled": true, "visible": true},
        }),
        "{}",
        b_restored.frame
    );

    // Host ceiling showAgentCursor=false keeps enabled=false even when no run disables it.
    app.set_host_cursor_allowed(false);
    let b_ceiling = run_cell(
        "t-b",
        "run-b",
        "b3",
        "const setRes = await screen.cursor.setEnabled(true); const stateRes = await screen.cursor.state(); return { setRes, stateRes }",
    )
    .await;
    assert_eq!(
        b_ceiling.frame["value"],
        json!({
            "setRes": {"enabled": false, "visible": false},
            "stateRes": {"enabled": false, "visible": false},
        }),
        "{}",
        b_ceiling.frame
    );
}

#[tokio::test]
async fn the_gate_caps_code_cells_at_4_and_five_waiting_screen_cells_all_end() {
    use goat2_host_kit::exec_concurrency::{ConcurrencyError, ExecutionLane};

    let s = Arc::new(Supervisor::new(path()));
    let gate = s.concurrency_gate();

    // Non-screen lane allows 4 parallel permits and rejects the 5th.
    let n1 = gate.try_acquire(ExecutionLane::NonScreen).unwrap();
    let n2 = gate.try_acquire(ExecutionLane::NonScreen).unwrap();
    let n3 = gate.try_acquire(ExecutionLane::NonScreen).unwrap();
    let n4 = gate.try_acquire(ExecutionLane::NonScreen).unwrap();
    assert!(matches!(
        gate.try_acquire(ExecutionLane::NonScreen),
        Err(ConcurrencyError::NonScreenCapacityFull { cap: 4 })
    ));

    // Screen lane enforces strict single-screen exclusion without starving on non-screen permits.
    let s1 = gate.try_acquire(ExecutionLane::Screen).unwrap();
    assert!(matches!(
        gate.try_acquire(ExecutionLane::Screen),
        Err(ConcurrencyError::ScreenBusy)
    ));
    drop((n1, n2, n3, n4, s1));
    assert_eq!(gate.active_non_screen(), 0);
    assert_eq!(gate.active_screen(), 0);

    // P0-3 deadlock regression: 5 concurrent Screen tickets admitted BEFORE any run() starts
    // MUST all complete cleanly without AB-BA deadlock between `slots` (cap 4) and `Screen` (cap 1).
    let tickets: Vec<_> = ["t1", "t2", "t3", "t4", "t5"]
        .into_iter()
        .map(|tid| (tid, s.admit(tid).unwrap()))
        .collect();
    let mut handles = Vec::new();
    for (tid, ticket) in tickets {
        let sup = Arc::clone(&s);
        handles.push(tokio::spawn(async move {
            sup.run(ticket, request(tid, "return 1", false)).await
        }));
    }
    for handle in handles {
        let res = tokio::time::timeout(Duration::from_secs(30), handle)
            .await
            .expect("5 concurrent Screen tickets must not AB-BA deadlock")
            .unwrap()
            .unwrap();
        assert_eq!(res.frame["value"], 1);
    }
    assert_eq!(s.concurrency_gate().active_screen(), 0);
}

#[path = "lane_tests.rs"]
mod lane_tests;
/// Audit #6 P1-2: `Supervisor::shutdown()` must kill and reap all idle and active
/// `goat2-screen-cell` children, return all `live_slots` permits, and reject new admissions.
#[tokio::test]
async fn shutdown_kills_idle_and_active_cells_and_rejects_new_admissions() {
    use crate::screen::app_port::{
        AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct BlockingApp {
        entered: AtomicUsize,
        entered_notify: Notify,
    }

    #[async_trait::async_trait]
    impl AppEngine for BlockingApp {
        async fn readiness(&self, _thread: &goat2_contracts::ThreadId) -> AppReadiness {
            AppReadiness::Ready
        }

        async fn call(
            &self,
            _ctx: AppCallCtx,
            _method: AppMethod,
            _args: Value,
        ) -> Result<AppReply, AppError> {
            self.entered.fetch_add(1, Ordering::SeqCst);
            self.entered_notify.notify_waiters();
            std::future::pending().await
        }
    }

    let blocking_app = Arc::new(BlockingApp {
        entered: AtomicUsize::new(0),
        entered_notify: Notify::new(),
    });
    let s = Arc::new(
        Supervisor::with_app_engine(path(), Some(blocking_app.clone()))
            .with_single_screen_exclusion(false),
    );
    // Leave one live screen-cell process cached as idle.
    let idle_res = cell(&s, "idle-thread", "c1", "return 42", false).await;
    assert_eq!(idle_res.frame["value"], 42);
    assert_eq!(
        s.live_slots.available_permits(),
        CAPACITY - 1,
        "idle screen child holds a live slot before shutdown"
    );

    // Start a second screen-cell process that blocks inside an awaited host call (avoiding the
    // 60 ms SYNC_CPU_SLICE on synchronous JS spin loops).
    let active_ticket = s.admit("active-thread").unwrap();
    let sup = Arc::clone(&s);
    let active = tokio::spawn(async move {
        sup.run(
            active_ticket,
            request("active-thread", "await screen.list_apps()", false),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let notified = blocking_app.entered_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if blocking_app.entered.load(Ordering::SeqCst) >= 1 {
                break;
            }
            notified.await;
        }
    })
    .await
    .expect("active cell must enter BlockingApp::call before shutdown");
    assert_eq!(
        s.live_slots.available_permits(),
        CAPACITY - 2,
        "both idle and active screen children hold live slots"
    );

    s.shutdown().await;

    let active_out = tokio::time::timeout(Duration::from_secs(5), active)
        .await
        .expect("active cell must terminate promptly on shutdown")
        .unwrap();
    assert!(
        matches!(active_out, Err(SupervisorError::Stopped)),
        "active cell must return Stopped on shutdown"
    );
    assert_eq!(
        s.live_slots.available_permits(),
        CAPACITY,
        "all screen-cell live slots must be returned after shutdown"
    );
    assert!(
        s.threads.lock().unwrap().is_empty(),
        "threads map must be cleared after shutdown"
    );
    assert!(
        matches!(s.admit("post-shutdown"), Err(SupervisorError::Stopped)),
        "new admissions must be rejected after shutdown"
    );
}
