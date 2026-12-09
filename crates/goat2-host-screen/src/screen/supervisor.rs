//! Per-thread child ownership, capacity and cancellation.
pub use super::child::SecretVaultPolicy;
use super::child::{CellRequest, ChildError, ScreenChild};
use serde_json::Value;
use std::{
    collections::HashMap,
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex, Weak},
    task::{Context, Poll},
    time::{Duration, Instant},
};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};

const IDLE: Duration = Duration::from_secs(10 * 60);
const CAPACITY: usize = 4;
/// Reserved lease-key prefix for ephemeral/named CLI REPL sessions (`POST /api/repl/run`).
const REPL_SESSION_PREFIX: &str = "repl-session:";
/// Upper bound on retained idle/dead non-REPL thread records (for `context_reset` tracking).
const MAX_RETAINED_DEAD_THREADS: usize = 256;

fn is_ephemeral_repl_key(thread_id: &str) -> bool {
    thread_id.starts_with(REPL_SESSION_PREFIX)
}

fn is_prunable_thread(thread: &Arc<Thread>, expected_strong_count: usize) -> bool {
    if Arc::strong_count(thread) != expected_strong_count {
        return false;
    }
    let mut state = thread.state.lock().unwrap();
    if state.child.is_none() && !state.busy && !state.reserved {
        if let Some(timer) = state.timer.take() {
            timer.abort();
        }
        true
    } else {
        false
    }
}

fn prune_thread_if_dead(threads: &mut HashMap<String, Arc<Thread>>, thread_id: &str) {
    let can_remove = threads
        .get(thread_id)
        .is_some_and(|thread| is_prunable_thread(thread, 1));
    if can_remove {
        threads.remove(thread_id);
    }
}

/// Prunes dead/idle `repl-session:*` entries unconditionally and bounds retained dead non-REPL
/// thread records to `MAX_RETAINED_DEAD_THREADS`, holding at most one `thread.state` lock at a time.
fn prune_dead_threads(threads: &mut HashMap<String, Arc<Thread>>, skip_key: Option<&str>) {
    let mut to_remove: Vec<String> = Vec::new();
    let check_non_repl = threads.len() > MAX_RETAINED_DEAD_THREADS;
    let mut dead_non_repl: Vec<(Option<Instant>, String)> = Vec::new();

    for (id, thread) in threads.iter() {
        if skip_key == Some(id.as_str()) {
            continue;
        }
        if Arc::strong_count(thread) != 1 {
            continue;
        }
        if is_ephemeral_repl_key(id) {
            if is_prunable_thread(thread, 1) {
                to_remove.push(id.clone());
            }
        } else if check_non_repl {
            let state = thread.state.lock().unwrap();
            if state.child.is_none() && !state.busy && !state.reserved {
                dead_non_repl.push((state.last_used, id.clone()));
            }
        }
    }

    for key in to_remove {
        threads.remove(&key);
    }

    if dead_non_repl.len() > MAX_RETAINED_DEAD_THREADS {
        dead_non_repl.sort_by_key(|(at, _)| *at);
        let overflow = dead_non_repl.len() - MAX_RETAINED_DEAD_THREADS;
        for (_, key) in dead_non_repl.into_iter().take(overflow) {
            prune_thread_if_dead(threads, &key);
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SupervisorError {
    #[error("a screen cell is already pending for this thread")]
    PendingLimit,
    #[error("screen cell stopped")]
    Stopped,
    #[error("computer use is halted by an emergency stop")]
    EmergencyStopped,
    #[error(transparent)]
    Child(#[from] ChildError),
}

#[cfg(test)]
mod tests {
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
        let scratch = PathBuf::from(std::env::var_os("HOME").unwrap())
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
        let s = Supervisor::with_app_engine(path(), Some(app.clone())).with_browser_policy(
            Arc::new(crate::screen::browser_policy::AllowAllBrowserPolicy),
        );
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
        let s = Arc::new(Supervisor::with_app_engine(
            path(),
            Some(blocking_app.clone()),
        ));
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
        let mut next =
            Box::pin(s.run(s.admit("next").unwrap(), request("next", "return 2", false)));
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
                Err(err) => panic!(
                    "expected Err(SupervisorError::Stopped) for handle[{idx}], got Err({err:?})"
                ),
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
        let mut waiting =
            Box::pin(s.run(s.admit("t").unwrap(), request("waiting", "return 1", false)));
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
        let scratch = PathBuf::from(std::env::var_os("HOME").unwrap())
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
}

pub struct CellResult {
    pub frame: Value,
    pub waited: bool,
    pub context_reset: bool,
    pub possibly_landed_call_ids: Vec<u64>,
    pub poisoned: bool,
    pub state_restored_to: Option<String>,
    pub needs_human: Option<Box<super::goat_port::CellNeedsHumanAbort>>,
    pub unknown_outcome: Option<(u32, String)>,
}

#[derive(Default)]
struct State {
    busy: bool,
    reserved: bool,
    active_mode: Option<super::goat_port::CellMode>,
    child: Option<Session>,
    lost: bool,
    last_good_cell_id: Option<String>,
    idle_generation: u64,
    last_used: Option<Instant>,
    timer: Option<tokio::task::JoinHandle<()>>,
}

struct Session {
    child: Option<ScreenChild>,
    live: Option<OwnedSemaphorePermit>,
    reaped: bool,
}

impl Session {
    fn child(&mut self) -> &mut ScreenChild {
        self.child.as_mut().expect("live session has a child")
    }
    async fn kill(&mut self) {
        self.child().kill().await;
        self.reaped = true;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        let (Some(mut child), Some(permit)) = (self.child.take(), self.live.take()) else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                child.kill().await;
                drop(permit);
            });
        }
    }
}

struct Startup {
    cancel: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<Session, ChildError>>,
}

impl Drop for Startup {
    fn drop(&mut self) {
        self.cancel.send_replace(true);
    }
}

struct Thread {
    state: Mutex<State>,
    bindings: Arc<Mutex<super::child::Bindings>>,
    cancel: watch::Sender<u64>,
}

impl Default for Thread {
    fn default() -> Self {
        let (cancel, _) = watch::channel(0);
        Self {
            state: Mutex::new(State::default()),
            bindings: Arc::new(Mutex::new(super::child::Bindings::default())),
            cancel,
        }
    }
}

/// The ticket is reserved under the host's run fence, before that fence is released.
pub struct Ticket {
    thread_id: String,
    landed: Arc<Mutex<std::collections::BTreeSet<u64>>>,
    images: Arc<Mutex<Vec<super::app_port::AppImage>>>,
    actions: Arc<Mutex<CellActions>>,
    thread: Arc<Thread>,
    threads: Weak<Mutex<HashMap<String, Arc<Thread>>>>,
    cancel: watch::Receiver<u64>,
    owns_child: bool,
    finished: bool,
    slot: Slot,
    idle_ready: Arc<Notify>,
}

impl Ticket {
    pub fn landed_calls(&self) -> Arc<Mutex<std::collections::BTreeSet<u64>>> {
        self.landed.clone()
    }

    /// Screenshots the cell's app calls returned, in call order; the caller attaches the ones
    /// whose imageRef the cell returned and drops the rest.
    pub fn images(&self) -> Arc<Mutex<Vec<super::app_port::AppImage>>> {
        self.images.clone()
    }

    /// What the cell's calls did, for its row's action label.
    pub fn actions(&self) -> Arc<Mutex<CellActions>> {
        self.actions.clone()
    }
}

/// Callback storing a validated PNG data URL into the host's bounded surface-icon cache and
/// returning its 64-hex SHA-256 digest.
pub type SurfaceIconStoreFn = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Returns the canonical `scheme://host[:port]` origin of an `http`/`https` URL, or `None`.
pub fn safe_http_origin(raw_url: &str) -> Option<String> {
    let parsed = url::Url::parse(raw_url.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let origin = parsed.origin();
    if !origin.is_tuple() {
        return None;
    }
    Some(origin.ascii_serialization())
}

/// Drops any `ScreenCallMeta` subject or error code altered by secret redaction.
pub fn scrub_screen_calls(
    calls: Vec<goat2_contracts::ScreenCallMeta>,
    redact: impl Fn(&str) -> String,
) -> Vec<goat2_contracts::ScreenCallMeta> {
    calls
        .into_iter()
        .map(|mut call| {
            if call
                .subject
                .as_ref()
                .is_some_and(|subject| redact(&subject.label) != subject.label)
            {
                call.subject = None;
            }
            if call
                .error_code
                .as_ref()
                .is_some_and(|code| redact(code) != *code)
            {
                call.error_code = None;
            }
            call
        })
        .collect()
}

/// Drops any `ScreenTargetLabel` whose display label, bundle id, or tab id is altered by secret
/// redaction. Extracted here so `goat2-host-core` stays below its line-count ratchet.
pub fn scrub_screen_targets(
    raw_targets: Vec<goat2_contracts::ScreenTargetLabel>,
    redact: impl Fn(&str) -> String,
) -> Vec<goat2_contracts::ScreenTargetLabel> {
    raw_targets
        .into_iter()
        .filter(|t| {
            redact(&t.label) == t.label
                && t.bundle_id.as_deref().is_none_or(|b| redact(b) == b)
                && t.tab_id.as_deref().is_none_or(|id| redact(id) == id)
        })
        .collect()
}

/// The kinds of call a cell made, plus GOAT 1-grade safe metadata (action count, bounded
/// fixed-vocabulary step verbs, and sanitized app/tab target labels; never raw DOM/code/secrets).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CellActions {
    pub open: bool,
    pub launch: bool,
    pub input: bool,
    /// An app call was refused because computer-use permission is still waiting for the person
    /// (P3-U G36: the engine opened the needs-you request and refused NotSent).
    pub permission_pending: bool,
    pub action_count: u32,
    pub steps: Vec<String>,
    pub targets: Vec<goat2_contracts::ScreenTargetLabel>,
    pub calls: Vec<goat2_contracts::ScreenCallMeta>,
    /// Internal-only full origin per `"tab"` target index so subdomain/origin changes clear stale
    /// favicons (never serialized or persisted).
    tab_origins: HashMap<usize, String>,
}

const MAX_CELL_STEPS: usize = 16;
const MAX_CELL_TARGETS: usize = 4;

fn clean_bundle_id(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn clean_tab_id(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (base, popup_digits) = match trimmed.rsplit_once(":popup:") {
        Some((prefix, digits))
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (prefix, Some(digits))
        }
        _ => (trimmed, None),
    };
    let candidate = if base.starts_with('[') && base.ends_with(']') {
        serde_json::from_str::<serde_json::Value>(base)
            .ok()
            .and_then(|v| {
                let arr = v.as_array()?;
                if arr.len() != 4 {
                    return None;
                }
                let env_ok = arr[0].as_str().is_some_and(|s| !s.trim().is_empty());
                let thread_ok = arr[1].as_str().is_some_and(|s| !s.trim().is_empty());
                let epoch_ok = arr[2].is_null() || arr[2].is_string();
                let tab = arr[3].as_str()?.trim();
                (env_ok && thread_ok && epoch_ok && !tab.is_empty() && !tab.contains(":popup:"))
                    .then(|| match popup_digits {
                        Some(digits) => format!("{tab}:popup:{digits}"),
                        None => tab.to_owned(),
                    })
            })?
    } else {
        if base.contains(":popup:") {
            return None;
        }
        trimmed.to_owned()
    };
    clean_bundle_id(Some(&candidate))
}

impl CellActions {
    fn push_step(&mut self, verb: &'static str) {
        self.action_count = self.action_count.saturating_add(1);
        if self.steps.len() < MAX_CELL_STEPS {
            self.steps.push(verb.to_owned());
        }
    }

    pub(super) fn note_tab(&mut self, method: super::tabs::TabMethod) {
        use super::tabs::TabMethod::*;
        match method {
            Open | Navigate | Reload => self.open = true,
            Back | Forward | Click | RightClick | Hover | TypeText | PressKey | Scroll
            | SetValue | Drag | SelectText | Select | Dialog | Upload | Evaluate | FillSecret
            | FillLogin | FillCard | FillOneTimeCode | WriteSiteNote | Emulate | Route
            | Unroute => {
                self.input = true;
            }
            // Closing, reading, and managing tabs are not input of their own.
            Close | Observe | Logs | Screenshot | VerifyState | WaitFor | ListTabs | SelectTab
            | Claim | Keep | Status | ReadPage | Fetch | ReadSiteNote | Network | WsFrames
            | Analyze | WaitForFunction | Pdf | ExportHar => {}
        }
        let verb = match method {
            Open => "openTab",
            Navigate => "navigate",
            Back => "back",
            Forward => "forward",
            Close => "closeTab",
            Observe => "observe",
            Logs => "logs",
            ListTabs => "listTabs",
            SelectTab => "selectTab",
            Claim => "claim",
            Keep => "keep",
            Reload => "reload",
            Status => "status",
            ReadPage => "readPage",
            Select => "select",
            Evaluate => "evaluate",
            Dialog => "dialog",
            Upload => "upload",
            Screenshot => "screenshot",
            Click => "click",
            RightClick => "rightClick",
            Hover => "hover",
            TypeText => "typeText",
            PressKey => "pressKey",
            Scroll => "scroll",
            SetValue => "setValue",
            Drag => "drag",
            SelectText => "selectText",
            VerifyState => "verify",
            WaitFor => "waitFor",
            Fetch => "fetch",
            Emulate => "emulate",
            Network => "network",
            WsFrames => "wsFrames",
            Analyze => "analyze",
            WaitForFunction => "waitForFunction",
            Pdf => "pdf",
            ExportHar => "exportHar",
            Route => "route",
            Unroute => "unroute",
            FillSecret => "fillSecret",
            FillLogin => "fillLogin",
            FillCard => "fillCard",
            FillOneTimeCode => "fillOneTimeCode",
            ReadSiteNote => "readSiteNote",
            WriteSiteNote => "writeSiteNote",
        };
        self.push_step(verb);
    }

    pub(super) fn note_app(&mut self, method: super::app_port::AppMethod) {
        use super::app_port::AppMethod::*;
        match method {
            LaunchApp => self.launch = true,
            Click | RightClick | Hover | Drag | Scroll | TypeText | PressKey | SetValue
            | SelectText | InvokeMenu => self.input = true,
            ListApps | ListWindows | ListMenuBarExtras | BindApp | BringToFront | EndForeground
            | GetWindowState | GetAccessibilityTree | VerifyState | Screenshot | WaitFor => {}
        }
        let verb = match method {
            ListApps => "listApps",
            ListWindows => "listWindows",
            ListMenuBarExtras => "listMenuBarExtras",
            BindApp => "bindApp",
            LaunchApp => "launchApp",
            BringToFront => "bringToFront",
            EndForeground => "endForeground",
            GetWindowState => "getWindowState",
            GetAccessibilityTree => "getAccessibilityTree",
            VerifyState => "verify",
            Screenshot => "screenshot",
            Click => "click",
            RightClick => "rightClick",
            Hover => "hover",
            Drag => "drag",
            Scroll => "scroll",
            TypeText => "typeText",
            PressKey => "pressKey",
            SetValue => "setValue",
            SelectText => "selectText",
            InvokeMenu => "invokeMenu",
            WaitFor => "waitFor",
        };
        self.push_step(verb);
    }

    pub(super) fn note_phone(&mut self, method: super::phone_port::PhoneMethod) {
        use super::phone_port::PhoneMethod::*;
        match method {
            PhoneOpenApp => self.launch = true,
            PhoneTap | PhoneType | PhoneSwipe | PhonePress | PhonePressKey | PhoneFillSecret => {
                self.input = true
            }
            PhoneBind | PhoneDescribe | PhoneObserve | PhoneClaimControl | PhoneReleaseControl
            | PhoneEmergencyStop | PhoneWaitFor | PhoneWaitGone | PhoneWaitStable
            | PhoneReleaseHid | PhoneWaitAuth => {}
        }
        let verb = match method {
            PhoneBind => "phoneBind",
            PhoneDescribe => "phoneDescribe",
            PhoneObserve => "phoneObserve",
            PhoneTap => "phoneTap",
            PhoneType => "phoneType",
            PhoneSwipe => "phoneSwipe",
            PhonePress => "phonePress",
            PhoneOpenApp => "phoneOpenApp",
            PhoneFillSecret => "phoneFillSecret",
            PhoneClaimControl => "phoneClaimControl",
            PhoneReleaseControl => "phoneReleaseControl",
            PhoneEmergencyStop => "phoneEmergencyStop",
            PhonePressKey => "phonePressKey",
            PhoneWaitFor => "phoneWaitFor",
            PhoneWaitGone => "phoneWaitGone",
            PhoneWaitStable => "phoneWaitStable",
            PhoneReleaseHid => "phoneReleaseHid",
            PhoneWaitAuth => "phoneWaitAuth",
        };
        self.push_step(verb);
    }

    /// Record a safe desktop app target label (bounded to GOAT 1's 40-char `APP_NAME_MAX`,
    /// never falling back to a raw bundle id as display text), capped at [MAX_CELL_TARGETS].
    pub(super) fn note_app_target(&mut self, app_name: Option<&str>, bundle_id: Option<&str>) {
        const APP_NAME_MAX: usize = 40;
        let bundle_id = clean_bundle_id(bundle_id);
        let Some(raw_label) = goat2_contracts::validate_safe_cell_title_str(app_name) else {
            return;
        };
        let label: String = raw_label.chars().take(APP_NAME_MAX).collect();
        let label = label.trim().to_owned();
        if label.is_empty() {
            return;
        }
        if self
            .targets
            .iter()
            .any(|t| t.kind == "app" && t.label == label && t.bundle_id == bundle_id)
        {
            return;
        }
        if self.targets.len() >= MAX_CELL_TARGETS {
            return;
        }
        self.targets.push(goat2_contracts::ScreenTargetLabel {
            kind: "app".to_owned(),
            label,
            bundle_id,
            tab_id: None,
            icon_hash: None,
            extra: std::collections::BTreeMap::new(),
        });
    }

    /// Record a safe bounded phone target label (human device name plus optional curated OS app
    /// name; never raw device IDs or raw bundle IDs), capped at [MAX_CELL_TARGETS].
    pub(super) fn note_phone_target(
        &mut self,
        device_label: Option<&str>,
        bundle_id: Option<&str>,
    ) {
        const PHONE_LABEL_MAX: usize = 40;
        fn safe_phone_app_display_name(bundle_id: &str) -> Option<&'static str> {
            match bundle_id.trim() {
                "com.apple.Preferences" | "com.android.settings" => Some("Settings"),
                "com.apple.mobilesafari" => Some("Safari"),
                "com.android.chrome" => Some("Chrome"),
                "com.apple.MobileSMS" | "com.google.android.apps.messaging" => Some("Messages"),
                "com.apple.mobilenotes" => Some("Notes"),
                "com.apple.mobilecal" | "com.google.android.calendar" => Some("Calendar"),
                "com.apple.mobilemail" | "com.google.android.gm" => Some("Mail"),
                "com.apple.AppStore" | "com.android.vending" => Some("App Store"),
                "com.apple.mobileslideshow" | "com.google.android.apps.photos" => Some("Photos"),
                "com.apple.Maps" | "com.google.android.apps.maps" => Some("Maps"),
                "com.apple.springboard" => Some("Home Screen"),
                _ => None,
            }
        }
        let bundle_id = clean_bundle_id(bundle_id);
        let app_name = bundle_id.as_deref().and_then(safe_phone_app_display_name);
        let base_device = device_label
            .and_then(|raw| goat2_contracts::validate_safe_cell_title_str(Some(raw)))
            .filter(|s| !s.contains(['/', '\\']))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let raw_combined = match (base_device.as_deref(), app_name) {
            (Some(dev), Some(app)) if !dev.eq_ignore_ascii_case(app) => format!("{dev} · {app}"),
            (Some(dev), _) => dev.to_owned(),
            (None, Some(app)) => app.to_owned(),
            (None, None) => return,
        };
        let label: String = raw_combined.chars().take(PHONE_LABEL_MAX).collect();
        let label = label.trim().trim_end_matches('·').trim().to_owned();
        if label.is_empty() || label.contains(['/', '\\']) {
            return;
        }
        let matches_device = |existing_label: &str| -> bool {
            if existing_label == label {
                return true;
            }
            let Some(dev) = base_device.as_deref() else {
                return false;
            };
            let dev_prefix: String = dev.chars().take(PHONE_LABEL_MAX).collect();
            let dev_prefix = dev_prefix.trim();
            existing_label == dev_prefix
                || existing_label
                    .strip_prefix(dev_prefix)
                    .is_some_and(|rest| rest.starts_with(" · "))
        };
        if let Some(existing) = self
            .targets
            .iter_mut()
            .find(|t| t.kind == "phone" && matches_device(&t.label))
        {
            if app_name.is_some() || !existing.label.contains(" · ") {
                existing.label = label;
            }
            if bundle_id.is_some() {
                existing.bundle_id = bundle_id;
            }
            return;
        }
        if self.targets.len() >= MAX_CELL_TARGETS {
            return;
        }
        self.targets.push(goat2_contracts::ScreenTargetLabel {
            kind: "phone".to_owned(),
            label,
            bundle_id,
            tab_id: None,
            icon_hash: None,
            extra: std::collections::BTreeMap::new(),
        });
    }

    /// Record a privacy-narrow site label for an `http://` or `https://` tab URL matching GOAT 1
    /// `siteSubject`: registrable domain only (no per-user subdomains/preview tokens), `"localhost"`
    /// for loopback hosts, and `"web page"` for raw IP addresses or single-label intranet hosts.
    /// When `raw_tab_id` identifies a bound tab, updates that tab's target label in place so a
    /// single tab navigating across domains stays 1:1 with one target entry.
    pub(super) fn note_tab_url(
        &mut self,
        raw_url: &str,
        raw_tab_id: Option<&str>,
        icon_hash: Option<String>,
    ) {
        let Ok(parsed) = url::Url::parse(raw_url.trim()) else {
            return;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            return;
        }
        let Some(host) = parsed.host() else {
            return;
        };
        let origin = safe_http_origin(raw_url);
        let clean_hash =
            icon_hash.filter(|h| goat2_contracts::tool_output_meta::is_valid_surface_icon_hash(h));
        let label = match host {
            url::Host::Ipv4(ip) if ip.is_loopback() => "localhost".to_owned(),
            url::Host::Ipv6(ip) if ip.is_loopback() => "localhost".to_owned(),
            url::Host::Ipv4(_) | url::Host::Ipv6(_) => "web page".to_owned(),
            url::Host::Domain(domain) => {
                let d = domain.trim_end_matches('.').to_ascii_lowercase();
                if d == "localhost" || d.ends_with(".localhost") {
                    "localhost".to_owned()
                } else {
                    let parts: Vec<&str> = d.split('.').filter(|p| !p.is_empty()).collect();
                    if parts.len() < 2 {
                        "web page".to_owned()
                    } else {
                        const TLDS: &[&str] = &[
                            "com", "org", "net", "io", "dev", "app", "ai", "co", "me", "xyz",
                            "info", "edu", "gov", "de", "fr", "nl", "ch", "se", "no", "fi", "dk",
                            "it", "es", "pl", "cz", "ca", "us", "eu",
                        ];
                        if TLDS.contains(&parts[parts.len() - 1]) {
                            format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
                        } else {
                            "web page".to_owned()
                        }
                    }
                }
            }
        };
        let Some(label) = goat2_contracts::validate_safe_cell_title_str(Some(&label)) else {
            return;
        };
        let tab_id = clean_tab_id(raw_tab_id);
        if let Some(ref id) = tab_id {
            if let Some(idx) = self
                .targets
                .iter()
                .position(|t| t.kind == "tab" && t.tab_id.as_deref() == Some(id.as_str()))
            {
                let same_origin = origin.is_some()
                    && self.tab_origins.get(&idx).map(String::as_str) == origin.as_deref();
                let existing = &mut self.targets[idx];
                existing.label = label;
                if same_origin {
                    if clean_hash.is_some() {
                        existing.icon_hash = clean_hash;
                    }
                } else {
                    existing.icon_hash = clean_hash;
                    if let Some(next_origin) = origin {
                        self.tab_origins.insert(idx, next_origin);
                    } else {
                        self.tab_origins.remove(&idx);
                    }
                }
                return;
            }
        } else if let Some(idx) = self.targets.iter().position(|t| {
            t.kind == "tab" && t.label == label && t.bundle_id.is_none() && t.tab_id.is_none()
        }) {
            let same_origin = origin.is_some()
                && self.tab_origins.get(&idx).map(String::as_str) == origin.as_deref();
            if same_origin && clean_hash.is_some() {
                self.targets[idx].icon_hash = clean_hash;
            }
            return;
        }
        if self.targets.len() >= MAX_CELL_TARGETS {
            return;
        }
        let idx = self.targets.len();
        self.targets.push(goat2_contracts::ScreenTargetLabel {
            kind: "tab".to_owned(),
            label,
            bundle_id: None,
            tab_id,
            icon_hash: clean_hash,
            extra: std::collections::BTreeMap::new(),
        });
        if let Some(next_origin) = origin {
            self.tab_origins.insert(idx, next_origin);
        }
    }

    /// The row's label: the one kind it did, mixed for more than one, observe for none.
    pub fn kind(&self) -> goat2_contracts::ScreenCellActionKind {
        use goat2_contracts::ScreenCellActionKind as K;
        match (self.open, self.launch, self.input) {
            (false, false, false) => K::Observe,
            (true, false, false) => K::Open,
            (false, true, false) => K::Launch,
            (false, false, true) => K::Input,
            _ => K::Mixed,
        }
    }
}

enum Slot {
    Ready(Option<OwnedSemaphorePermit>),
    Waiting(
        Pin<
            Box<
                dyn Future<Output = Result<OwnedSemaphorePermit, tokio::sync::AcquireError>> + Send,
            >,
        >,
    ),
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if !self.finished {
            {
                let mut state = self.thread.state.lock().unwrap();
                state.busy = false;
                state.reserved = false;
                state.active_mode = None;
                state.lost |= self.owns_child;
                self.idle_ready.notify_waiters();
            }
            if is_ephemeral_repl_key(&self.thread_id)
                && let Some(threads) = self.threads.upgrade()
            {
                let mut map = threads.lock().unwrap();
                let can_remove = map.get(&self.thread_id).is_some_and(|entry| {
                    Arc::ptr_eq(entry, &self.thread) && is_prunable_thread(entry, 2)
                });
                if can_remove {
                    map.remove(&self.thread_id);
                }
            }
        }
    }
}

pub enum VaultAccess {
    Granted(tokio::sync::OwnedRwLockReadGuard<()>),
    Denied,
    Busy,
}
pub type VaultPolicy = Arc<dyn Fn(&str) -> VaultAccess + Send + Sync>;

/// Screen surfaces a host setting turned off (a built-in skill disabled in Settings): `tab` for
/// `browser`, `phone` for `phone-use`, `app` for `computer-use`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisabledScreenSurfaces {
    pub tab: bool,
    pub phone: bool,
    pub app: bool,
}

/// The host's check of which screen surfaces are off for a thread, read on every call so a
/// toggle applies to the next call of any cell (`screen.run` and `code.run`).
pub type SurfacePolicy = Arc<dyn Fn(&str) -> DisabledScreenSurfaces + Send + Sync>;

pub struct Supervisor {
    app_engine: Option<Arc<dyn super::app_port::AppEngine>>,
    /// The local engine wrapped with `screen.app({ host })` routing, once a Pen 2 transport is attached.
    routed_app_engine: std::sync::OnceLock<Arc<dyn super::app_port::AppEngine>>,
    phone_engine: Option<Arc<dyn super::phone_port::PhoneEngine>>,
    tab_port: Option<Arc<dyn super::relay::TabPort>>,
    cursor_phases: Option<crate::cursor::ScreenCursorPhases>,
    site_notes: Option<Arc<super::site_notes::SiteNotesStore>>,
    emergency_stop: Option<watch::Receiver<goat2_contracts::ComputerUseControlState>>,
    stop_generation: watch::Sender<u64>,
    /// Whether agents may use browser tabs, read at every tab call. Defaults to deny-all.
    browser_policy: Arc<dyn super::browser_policy::BrowserPolicySource>,
    secret_requests: Mutex<Option<Arc<crate::secrets::SecretRequests>>>,
    vault_policy: Mutex<Option<VaultPolicy>>,
    surface_policy: Mutex<Option<SurfacePolicy>>,
    threads: Arc<Mutex<HashMap<String, Arc<Thread>>>>,
    slots: Arc<Semaphore>,
    live_slots: Arc<Semaphore>,
    idle_ready: Arc<Notify>,
    path: PathBuf,
    idle: Duration,
}

impl Supervisor {
    pub fn new(path: PathBuf) -> Self {
        Self::with_idle(path, IDLE)
    }
    /// The `goat2-screen-cell` helper this supervisor spawns.
    pub fn helper_path(&self) -> &std::path::Path {
        &self.path
    }
    pub fn with_app_engine(
        path: PathBuf,
        app_engine: Option<Arc<dyn super::app_port::AppEngine>>,
    ) -> Self {
        let mut supervisor = Self::new(path);
        supervisor.app_engine = app_engine;
        supervisor
    }
    /// This machine's own desktop engine (never the routed one): the owner side of a remote app
    /// call runs here so a command from another machine is never routed again.
    pub fn app_engine(&self) -> Option<&Arc<dyn super::app_port::AppEngine>> {
        self.app_engine.as_ref()
    }
    /// Lets screen cells reach other machines' desktops with `screen.app({ host })` through
    /// `transport`. The first transport wins; without a local engine there is nothing to route.
    pub fn set_remote_app_transport(
        &self,
        transport: Arc<dyn super::remote_app::RemoteAppTransport>,
    ) {
        if let Some(local) = &self.app_engine {
            let _ = self.routed_app_engine.get_or_init(|| {
                Arc::new(super::remote_app::RoutingAppEngine::new(
                    local.clone(),
                    transport,
                ))
            });
        }
    }
    /// The engine screen cells call: the routed one when a transport is attached, else the local one.
    pub fn cell_app_engine(&self) -> Option<Arc<dyn super::app_port::AppEngine>> {
        self.routed_app_engine
            .get()
            .cloned()
            .or_else(|| self.app_engine.clone())
    }
    /// The Tier-1 phone automation engine behind `screen.phone()`.
    pub fn with_phone_engine(
        mut self,
        phone_engine: Option<Arc<dyn super::phone_port::PhoneEngine>>,
    ) -> Self {
        self.phone_engine = phone_engine;
        self
    }
    /// Returns the Tier-1 phone automation engine attached to this supervisor, when configured.
    pub fn phone_engine(&self) -> Option<&Arc<dyn super::phone_port::PhoneEngine>> {
        self.phone_engine.as_ref()
    }
    /// Emergency-stops all devices managed by the configured phone engine, when attached.
    pub async fn emergency_stop_phone(&self) -> Option<Value> {
        match self.phone_engine.as_ref() {
            Some(engine) => Some(engine.emergency_stop_all().await),
            None => None,
        }
    }
    /// Resumes all devices managed by the configured phone engine after an emergency stop.
    pub async fn resume_phone(&self) -> Option<Value> {
        match self.phone_engine.as_ref() {
            Some(engine) => Some(engine.resume_all().await),
            None => None,
        }
    }
    /// Resumes a single device managed by the configured phone engine.
    pub async fn resume_phone_device(&self, device_id: &str) {
        if let Some(engine) = self.phone_engine.as_ref() {
            engine.resume_device(device_id).await;
        }
    }
    /// The desktop tab relay screen cells reach tabs through.
    pub fn with_tab_port(mut self, tab_port: Option<Arc<dyn super::relay::TabPort>>) -> Self {
        self.tab_port = tab_port;
        self
    }
    /// The host-owned agent cursor phase tracker for live cursor snapshot emissions.
    pub fn with_cursor_phases(
        mut self,
        cursor_phases: Option<crate::cursor::ScreenCursorPhases>,
    ) -> Self {
        self.cursor_phases = cursor_phases;
        self
    }
    /// The host-owned per-origin site notes store delivered once per `(thread, origin)` to `tab.note`.
    pub fn with_site_notes(
        mut self,
        site_notes: Option<Arc<super::site_notes::SiteNotesStore>>,
    ) -> Self {
        self.site_notes = site_notes;
        self
    }
    /// The live agent browser policy every tab call checks first (Part 6A-4). Without it the
    /// supervisor keeps its deny-all default and agents cannot use tabs.
    pub fn with_browser_policy(
        mut self,
        policy: Arc<dyn super::browser_policy::BrowserPolicySource>,
    ) -> Self {
        self.browser_policy = policy;
        self
    }
    /// Live host-wide computer-use emergency stop signal observed on cell admission and tab calls.
    pub fn with_emergency_stop(
        mut self,
        rx: Option<watch::Receiver<goat2_contracts::ComputerUseControlState>>,
    ) -> Self {
        self.emergency_stop = rx;
        self
    }
    /// Whether a host-wide computer-use emergency stop is currently active.
    pub fn is_emergency_stopped(&self) -> bool {
        self.emergency_stop
            .as_ref()
            .is_some_and(|rx| rx.borrow().emergency_stopped)
    }
    /// The host-owned secret request service for tab credential fills (`tab.fillSecret`, etc.).
    pub fn with_secret_requests(
        self,
        secret_requests: Option<Arc<crate::secrets::SecretRequests>>,
    ) -> Self {
        *self.secret_requests.lock().unwrap() = secret_requests;
        self
    }
    /// Attaches the host-owned secret request service after construction (once initialized).
    pub fn set_secret_requests(&self, secret_requests: Arc<crate::secrets::SecretRequests>) {
        *self.secret_requests.lock().unwrap() = Some(secret_requests);
    }
    /// Installs the host's per-thread vault authorization check.
    pub fn set_vault_policy(&self, policy: VaultPolicy) {
        *self.vault_policy.lock().unwrap() = Some(policy);
    }
    /// Installs the host's per-call check of which screen surfaces are turned off.
    pub fn set_surface_policy(&self, policy: SurfacePolicy) {
        *self.surface_policy.lock().unwrap() = Some(policy);
    }
    /// Returns the cursor phase tracker used by screen cells in this supervisor, when attached.
    pub fn cursor_phases(&self) -> Option<&crate::cursor::ScreenCursorPhases> {
        self.cursor_phases.as_ref()
    }
    /// Returns the per-origin site notes store attached to this supervisor, when configured.
    pub fn site_notes(&self) -> Option<&Arc<super::site_notes::SiteNotesStore>> {
        self.site_notes.as_ref()
    }
    pub fn with_idle(path: PathBuf, idle: Duration) -> Self {
        Self {
            app_engine: None,
            routed_app_engine: std::sync::OnceLock::new(),
            phone_engine: None,
            tab_port: None,
            cursor_phases: None,
            site_notes: None,
            emergency_stop: None,
            stop_generation: watch::channel(0u64).0,
            browser_policy: Arc::new(super::browser_policy::DenyAllBrowserPolicy),
            secret_requests: Mutex::new(None),
            vault_policy: Mutex::new(None),
            surface_policy: Mutex::new(None),
            threads: Arc::new(Mutex::new(HashMap::new())),
            slots: Arc::new(Semaphore::new(CAPACITY)),
            live_slots: Arc::new(Semaphore::new(CAPACITY)),
            idle_ready: Arc::new(Notify::new()),
            path,
            idle,
        }
    }

    pub fn admit(&self, thread_id: &str) -> Result<Ticket, SupervisorError> {
        let mut threads = self.threads.lock().unwrap();
        prune_dead_threads(&mut threads, Some(thread_id));
        let thread = threads.entry(thread_id.to_owned()).or_default().clone();
        let mut state = thread.state.lock().unwrap();
        if state.busy {
            return Err(SupervisorError::PendingLimit);
        }
        state.busy = true;
        let cancel = thread.cancel.subscribe();
        // Poll once while serializing admissions: Tokio's semaphore queues on first poll.
        let mut acquire = Box::pin(self.slots.clone().acquire_owned());
        let mut cx = Context::from_waker(futures_util::task::noop_waker_ref());
        let slot = match acquire.as_mut().poll(&mut cx) {
            Poll::Ready(Ok(permit)) => Slot::Ready(Some(permit)),
            Poll::Ready(Err(_)) => unreachable!("supervisor semaphore remains open"),
            Poll::Pending => Slot::Waiting(acquire),
        };
        state.reserved = matches!(&slot, Slot::Ready(_));
        drop(state);
        drop(threads);
        Ok(Ticket {
            thread_id: thread_id.to_owned(),
            landed: Arc::default(),
            images: Arc::default(),
            actions: Arc::default(),
            thread,
            threads: Arc::downgrade(&self.threads),
            cancel,
            owns_child: false,
            finished: false,
            slot,
            idle_ready: self.idle_ready.clone(),
        })
    }

    pub fn cancel(&self, thread_id: &str) {
        if let Some(thread) = self.threads.lock().unwrap().get(thread_id) {
            let _state = thread.state.lock().unwrap();
            thread.cancel.send_modify(|n| *n = n.wrapping_add(1));
            if let Some(phases) = &self.cursor_phases {
                let targets: Vec<_> = {
                    let mut bindings = thread
                        .bindings
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    std::mem::take(&mut bindings.cursor_targets)
                };
                for target in &targets {
                    phases.ended(target, crate::cursor::CursorHideReason::Ended);
                }
            }
        }
        if let Some(engine) = &self.app_engine {
            engine.clear_thread_cursors(thread_id);
        }
    }

    /// Cancels every active or pending screen-mode cell across all threads and hides tracked
    /// browser/desktop cursor targets. `CellMode::Code` cells remain alive for non-screen tool
    /// calls while any in-flight or subsequent tab call inside them is aborted immediately via the
    /// live emergency-stop watch channel in `ScreenChild`.
    pub fn cancel_screen_cells(&self) -> Vec<String> {
        self.stop_generation
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        let entries: Vec<(String, Arc<Thread>)> = self
            .threads
            .lock()
            .unwrap()
            .iter()
            .map(|(id, thread)| (id.clone(), thread.clone()))
            .collect();
        let mut cancelled = Vec::new();
        for (thread_id, thread) in entries {
            let cancel_cell = {
                let state = thread.state.lock().unwrap();
                let is_screen_cell = state.active_mode == Some(super::goat_port::CellMode::Screen)
                    || (state.busy && state.active_mode != Some(super::goat_port::CellMode::Code));
                if is_screen_cell {
                    thread.cancel.send_modify(|n| *n = n.wrapping_add(1));
                }
                is_screen_cell
            };
            let cursor_targets: Vec<_> = {
                let mut bindings = thread
                    .bindings
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                std::mem::take(&mut bindings.cursor_targets)
            };
            let had_cursors = !cursor_targets.is_empty();
            if let Some(phases) = &self.cursor_phases {
                for target in &cursor_targets {
                    phases.ended(target, crate::cursor::CursorHideReason::Ended);
                }
            }
            if cancel_cell || had_cursors {
                if let Some(engine) = &self.app_engine {
                    engine.clear_thread_cursors(&thread_id);
                }
                cancelled.push(thread_id);
            }
        }
        cancelled
    }

    /// Updates agent-requested native cursor visibility (`screen.cursor.setEnabled`) on the
    /// configured app engine within the host's `showAgentCursor` setting.
    pub async fn set_agent_cursor_enabled(&self, enabled: bool) -> bool {
        match self.app_engine.as_ref() {
            Some(engine) => engine.set_agent_cursor_enabled(enabled).await,
            None => false,
        }
    }

    /// Cleans up any residual native desktop overlay belonging to a finished run.
    pub fn finish_cursor_run(&self, run_id: &str) {
        if let Some(engine) = &self.app_engine {
            engine.finish_cursor_run(run_id);
        }
    }

    /// Take the least recently used idle child, retaining its live permit until it is reaped.
    fn evict_idle(&self) -> Option<Session> {
        let mut threads = self.threads.lock().unwrap();
        // Inspect each thread sequentially (at most one `thread.state` lock held at a time) so we
        // never hold O(N) mutexes simultaneously. If the selected victim's child is taken or
        // reserved by its own cell between scan and removal, retry to pick the next evictable one.
        let evicted = loop {
            let mut oldest: Option<(Instant, String)> = None;
            for (id, thread) in threads.iter() {
                let state = thread.state.lock().unwrap();
                if state.reserved {
                    continue;
                }
                if state.child.is_some()
                    && let Some(at) = state.last_used
                    && oldest.as_ref().is_none_or(|(best_at, _)| at < *best_at)
                {
                    oldest = Some((at, id.clone()));
                }
            }
            let Some((_, victim_id)) = oldest else {
                break None;
            };
            let Some(victim) = threads.get(&victim_id) else {
                continue;
            };
            let mut state = victim.state.lock().unwrap();
            if state.reserved {
                continue;
            }
            let Some(child) = state.child.take() else {
                continue;
            };
            state.lost = true;
            if let Some(timer) = state.timer.take() {
                timer.abort();
            }
            break Some(child);
        };
        prune_dead_threads(&mut threads, None);
        evicted
    }

    pub async fn run(
        &self,
        ticket: Ticket,
        request: CellRequest<'_>,
    ) -> Result<CellResult, SupervisorError> {
        self.run_with_secret_policy(ticket, request, SecretVaultPolicy::Allowed)
            .await
    }

    pub async fn run_with_secret_policy(
        &self,
        mut ticket: Ticket,
        request: CellRequest<'_>,
        secret_policy: SecretVaultPolicy,
    ) -> Result<CellResult, SupervisorError> {
        let mode = request.mode;
        let cancel_error = || {
            if mode == super::goat_port::CellMode::Screen && self.is_emergency_stopped() {
                SupervisorError::EmergencyStopped
            } else {
                SupervisorError::Stopped
            }
        };
        if mode == super::goat_port::CellMode::Screen && self.is_emergency_stopped() {
            return Err(SupervisorError::EmergencyStopped);
        }
        ticket.thread.state.lock().unwrap().active_mode = Some(mode);
        if mode == super::goat_port::CellMode::Screen && self.is_emergency_stopped() {
            return Err(SupervisorError::EmergencyStopped);
        }
        let (permit, waited) = match &mut ticket.slot {
            Slot::Ready(permit) => (permit.take().expect("ticket used once"), false),
            Slot::Waiting(acquire) => {
                let permit = tokio::select! { biased;
                    _ = ticket.cancel.changed() => return Err(cancel_error()),
                    permit = acquire => permit.expect("supervisor semaphore remains open"),
                };
                (permit, true)
            }
        };
        ticket.thread.state.lock().unwrap().reserved = true;
        if ticket.cancel.has_changed().unwrap_or(true) {
            return Err(cancel_error());
        }
        if mode == super::goat_port::CellMode::Screen && self.is_emergency_stopped() {
            return Err(SupervisorError::EmergencyStopped);
        }
        let mut child = {
            let mut state = ticket.thread.state.lock().unwrap();
            let mut child = state.child.take();
            if let Some(existing) = child.as_mut() {
                match existing.child().is_alive() {
                    Ok(true) => {}
                    Ok(false) => {
                        state.lost = true;
                        child = None;
                    }
                    Err(error) => {
                        state.lost = true;
                        return Err(ChildError::Io(error).into());
                    }
                }
            }
            child
        };
        ticket.owns_child = child.is_some();
        if child.is_none() {
            let live = loop {
                let notified = self.idle_ready.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if let Ok(permit) = self.live_slots.clone().try_acquire_owned() {
                    break permit;
                }
                if let Some(mut idle) = self.evict_idle() {
                    idle.kill().await;
                    drop(idle);
                    continue;
                }
                tokio::select! { biased;
                    _ = ticket.cancel.changed() => return Err(cancel_error()),
                    permit = self.live_slots.clone().acquire_owned() => break permit.expect("live semaphore remains open"),
                    _ = &mut notified => {},
                }
            };
            // A dropped run signals startup too. The task retains the permit until the child
            // exits; a successfully booted result owns the same reaping guard as any session.
            let path = self.path.clone();
            let (cancel, receiver) = watch::channel(false);
            let task = tokio::spawn(async move {
                let child = ScreenChild::spawn_cancellable(&path, receiver).await?;
                Ok(Session {
                    child: Some(child),
                    live: Some(live),
                    reaped: false,
                })
            });
            let mut startup = Startup { cancel, task };
            let spawned = tokio::select! { biased;
                _ = ticket.cancel.changed() => return Err(cancel_error()),
                result = &mut startup.task => result.map_err(|_| ChildError::Io(std::io::Error::other("screen child startup task failed")))??,
            };
            ticket.owns_child = true;
            child = Some(spawned);
        }
        if ticket.cancel.has_changed().unwrap_or(true) {
            return Err(cancel_error());
        }
        if mode == super::goat_port::CellMode::Screen && self.is_emergency_stopped() {
            return Err(SupervisorError::EmergencyStopped);
        }
        let mut child = child.expect("child was spawned");
        child.child().set_site_notes(self.site_notes.clone());
        child
            .child()
            .set_browser_policy(self.browser_policy.clone());
        child.child().set_phone_engine(self.phone_engine.clone());
        child
            .child()
            .set_surface_policy(self.surface_policy.lock().unwrap().clone());
        let reset = request.reset;
        let cell_id = request.cell_id.to_owned();
        let secret_requests = match secret_policy {
            SecretVaultPolicy::Allowed => self.secret_requests.lock().unwrap().clone(),
            SecretVaultPolicy::Disabled { .. } => None,
        };
        let vault_policy = self.vault_policy.lock().unwrap().clone();
        let emergency_stop_watch = super::child::EmergencyStopWatch {
            state: self.emergency_stop.clone(),
            generation: self.stop_generation.subscribe(),
        };
        let result = tokio::select! { biased;
            _ = ticket.cancel.changed() => {
                child.kill().await;
                // Emulation is cell-scoped, a stopped cell included; detached so a stop is never delayed.
                let (port, thread, bindings) = (self.tab_port.clone(), ticket.thread_id.clone(), ticket.thread.bindings.clone());
                tokio::spawn(async move {
                    super::tabs::reset_cell_routes(port.as_deref(), &thread, &bindings).await;
                    super::tabs::reset_cell_emulation(port.as_deref(), &thread, &bindings).await
                });
                return Err(cancel_error());
            },
            result = child.child().run_with_engine_and_secret_policy(request, &ticket.thread_id, self.cell_app_engine(), self.tab_port.clone(), self.cursor_phases.clone(), secret_requests, secret_policy, vault_policy, Some(emergency_stop_watch), ticket.thread.bindings.clone(), ticket.landed.clone(), ticket.images.clone(), ticket.actions.clone()) => result,
        };
        // Routes and emulation are cell-scoped: clear them on every tab this cell touched, however
        // the cell ended (routes first, so a held request is let go before anything else).
        super::tabs::reset_cell_routes(
            self.tab_port.as_deref(),
            &ticket.thread_id,
            &ticket.thread.bindings,
        )
        .await;
        super::tabs::reset_cell_emulation(
            self.tab_port.as_deref(),
            &ticket.thread_id,
            &ticket.thread.bindings,
        )
        .await;
        let (frame, needs_human, unknown_outcome, poisoned) = match result {
            Ok(outcome) => {
                let expired = outcome.poisoned
                    || outcome.needs_human.is_some()
                    || outcome.unknown_outcome.is_some()
                    || matches!(
                        outcome.frame["status"].as_str(),
                        Some("deadline" | "stopped" | "aborted")
                    );
                (
                    outcome.frame,
                    outcome.needs_human,
                    outcome.unknown_outcome,
                    expired,
                )
            }
            Err(ChildError::Deadline) => {
                let has_landed = !ticket.landed.lock().unwrap().is_empty();
                let synthetic = if has_landed {
                    serde_json::json!({
                        "t": "result",
                        "cellId": cell_id,
                        "status": "failed",
                        "error": {
                            "code": "unknown_outcome",
                            "message": "The cell deadline expired after a call may have landed; inspect the target before retrying."
                        },
                        "console": []
                    })
                } else {
                    serde_json::json!({
                        "t": "result",
                        "cellId": cell_id,
                        "status": "deadline",
                        "error": {
                            "code": "deadline",
                            "message": "Cell deadline exceeded."
                        },
                        "console": []
                    })
                };
                (synthetic, None, None, true)
            }
            Err(other) => return Err(other.into()),
        };
        if poisoned {
            child.kill().await;
        }
        let (context_reset, generation, state_restored_to) = {
            let mut state = ticket.thread.state.lock().unwrap();
            let context_reset = state.lost && !reset;
            let state_restored_to = if poisoned {
                state.last_good_cell_id.clone()
            } else {
                if frame["status"].as_str() == Some("completed") {
                    state.last_good_cell_id = Some(cell_id);
                }
                None
            };
            state.lost = poisoned;
            state.child = if poisoned { None } else { Some(child) };
            state.last_used = Some(Instant::now());
            if let Some(timer) = state.timer.take() {
                timer.abort();
            }
            state.idle_generation = state.idle_generation.wrapping_add(1);
            state.busy = false;
            state.reserved = false;
            state.active_mode = None;
            (context_reset, state.idle_generation, state_restored_to)
        };
        ticket.finished = true;
        self.idle_ready.notify_waiters();
        drop(permit);
        let possibly_landed_call_ids: Vec<u64> =
            ticket.landed.lock().unwrap().iter().copied().collect();
        let thread_id = ticket.thread_id.clone();
        let thread_arc = ticket.thread.clone();
        drop(ticket);
        if !poisoned {
            let thread = Arc::downgrade(&thread_arc);
            let threads_weak = Arc::downgrade(&self.threads);
            let timer_thread_id = thread_id.clone();
            let idle = self.idle;
            let timer = tokio::spawn(async move {
                tokio::time::sleep(idle).await;
                let Some(thread) = thread.upgrade() else {
                    return;
                };
                let child = {
                    let mut state = thread.state.lock().unwrap();
                    if state.idle_generation != generation {
                        return;
                    }
                    state.timer = None;
                    let child = state.child.take();
                    if child.is_some() {
                        state.lost = true;
                    }
                    child
                };
                if let Some(mut child) = child {
                    child.kill().await;
                }
                drop(thread);
                if is_ephemeral_repl_key(&timer_thread_id)
                    && let Some(threads) = threads_weak.upgrade()
                {
                    let mut map = threads.lock().unwrap();
                    prune_thread_if_dead(&mut map, &timer_thread_id);
                }
            });
            let mut state = thread_arc.state.lock().unwrap();
            if state.idle_generation == generation {
                state.timer = Some(timer);
            } else {
                timer.abort();
            }
            drop(state);
        }
        drop(thread_arc);
        if is_ephemeral_repl_key(&thread_id) {
            let mut map = self.threads.lock().unwrap();
            prune_thread_if_dead(&mut map, &thread_id);
        }
        Ok(CellResult {
            frame,
            waited,
            context_reset,
            possibly_landed_call_ids,
            poisoned,
            state_restored_to,
            needs_human,
            unknown_outcome,
        })
    }
}

#[cfg(test)]
mod phone_target_metadata_tests {
    use super::CellActions;

    #[test]
    fn note_phone_target_formats_safe_device_and_curated_app_without_leaking_raw_bundle() {
        let mut actions = CellActions::default();
        actions.note_phone_target(Some("GOAT Dev iPhone"), None);
        assert_eq!(actions.targets.len(), 1);
        assert_eq!(actions.targets[0].kind, "phone");
        assert_eq!(actions.targets[0].label, "GOAT Dev iPhone");
        assert_eq!(actions.targets[0].tab_id, None);

        // Curated OS app refines existing device target in place.
        actions.note_phone_target(Some("GOAT Dev iPhone"), Some("com.apple.Preferences"));
        assert_eq!(actions.targets.len(), 1);
        assert_eq!(actions.targets[0].label, "GOAT Dev iPhone · Settings");
        assert_eq!(
            actions.targets[0].bundle_id.as_deref(),
            Some("com.apple.Preferences")
        );

        // Follow-up bare-device action preserves refined app label without duplicating target.
        actions.note_phone_target(Some("GOAT Dev iPhone"), None);
        assert_eq!(actions.targets.len(), 1);
        assert_eq!(actions.targets[0].label, "GOAT Dev iPhone · Settings");

        // Opening another curated OS app updates the refined label in place.
        actions.note_phone_target(Some("GOAT Dev iPhone"), Some("com.apple.mobilesafari"));
        assert_eq!(actions.targets.len(), 1);
        assert_eq!(actions.targets[0].label, "GOAT Dev iPhone · Safari");

        // Unknown third-party bundle never leaks raw reverse-DNS string into display label.
        let mut other = CellActions::default();
        other.note_phone_target(Some("iPhone"), Some("com.example.secretinternal"));
        assert_eq!(other.targets.len(), 1);
        assert_eq!(other.targets[0].label, "iPhone");
        assert!(!other.targets[0].label.contains("secretinternal"));

        // Slash-bearing labels are rejected.
        let mut bad = CellActions::default();
        bad.note_phone_target(Some("bad/device"), None);
        assert!(bad.targets.is_empty());
    }
}
