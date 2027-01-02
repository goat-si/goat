//! AppEngine port implementation for CuaAppEngine (audited call dispatch, lifecycle delegation, clipboard).

use super::*;

impl CuaAppEngine {
    async fn write_audit_record(
        &self,
        record: crate::cua::audit_log::Record,
    ) -> std::io::Result<()> {
        let desk = Arc::clone(&self.desk);
        tokio::task::spawn_blocking(move || desk.audit(&record))
            .await
            .unwrap_or_else(|_| Err(std::io::Error::other("computer audit task failed")))
    }

    fn classify_terminal_audit(
        terminal: &mut crate::cua::audit_log::Record,
        result: &Result<AppReply, AppError>,
    ) {
        match result {
            Ok(reply) => {
                let category = reply.value.get("category").and_then(Value::as_str);
                let refusal_obj = reply.value.get("refusal").and_then(Value::as_object);
                if category == Some("refused")
                    && refusal_obj
                        .and_then(|r| r.get("recoverable"))
                        .and_then(Value::as_bool)
                        == Some(true)
                {
                    let code = refusal_obj
                        .and_then(|r| r.get("code"))
                        .and_then(Value::as_str)
                        .unwrap_or("driver_refused");
                    let raw_code = refusal_obj
                        .and_then(|r| r.get("refusalCode"))
                        .and_then(Value::as_str);
                    terminal.mark_refused_recoverable(code, raw_code);
                } else {
                    if category == Some("confirmed") && reply.effect == Effect::Started {
                        terminal.mark_completed();
                    }
                    terminal.classify(None);
                }
            }
            Err(error) => terminal.classify(Some(error)),
        }
    }
}

#[async_trait]
impl AppEngine for CuaAppEngine {
    async fn is_plan_mode(&self, thread: &ThreadId) -> bool {
        self.desk.plan_mode(thread).await
    }

    async fn readiness(&self, _thread: &ThreadId) -> AppReadiness {
        // An app call waits for the whole permission check.
        self.readiness_waiting(crate::cua::status::ProbeWait::Full)
            .await
    }

    async fn note_cell_shown(&self, thread: &ThreadId, value: &Value) {
        let mut inner = self.inner.lock().await;
        for (key, bound) in inner.bound.iter_mut() {
            if key.0 == *thread
                && let Some(tree) = bound.shown_tree.as_mut()
            {
                tree.note_shown(value);
            }
        }
    }

    async fn call(
        &self,
        ctx: AppCallCtx,
        method: AppMethod,
        args: Value,
    ) -> Result<AppReply, AppError> {
        if let Some(refusal) = goat2_host_screen::screen::remote_app::fence_refusal(&ctx.thread) {
            return Err(refusal);
        }
        let _idle_call = self.idle_reclaim.enter().await;
        self.ensure_idle_reclaim_task();
        let (pre_bundle, pre_window) = self.resolve_audit_target(&ctx, None);
        let attempt = crate::cua::audit_log::Record::new(&ctx, method, None, false, None);
        let attempt_res = self.write_audit_record(attempt).await;
        self.publish_activity();
        if let Err(err) = attempt_res {
            tracing::error!(
                target: "goat2_host::cua",
                audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                io_kind = ?err.kind(),
                "computer audit attempt write failed"
            );
            if method.is_effecting() && method != AppMethod::EndForeground {
                return Err(not_sent(
                    "computer_audit_unavailable",
                    "Computer use audit is unavailable.",
                    "Check the host data directory and try again.",
                ));
            }
        }
        // Measure action duration starting after the pre-audit write completes, and separate any
        // cold driver resolve/startup latency recorded inside `driver()`.
        let action_started = std::time::Instant::now();
        let result = match self.call_inner(&ctx, method, &args).await {
            Ok(reply) => Ok(reply),
            Err(error) => Err(self
                .explain_self_ui_refusal(&ctx, method, &args, error)
                .await),
        };
        let resolve_ms = self
            .inner
            .try_lock()
            .ok()
            .and_then(|mut inner| inner.last_driver_resolve_ms.take());
        let effect = match &result {
            Ok(reply) => reply.effect,
            Err(error) => error.effect(),
        };
        let is_ok_unknown = matches!(&result, Ok(reply) if reply.effect == Effect::Unknown);
        let action_elapsed_ms = action_started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let duration_ms = match resolve_ms {
            Some(r) => action_elapsed_ms.saturating_sub(r),
            None => action_elapsed_ms,
        };
        let mut terminal = crate::cua::audit_log::Record::new(
            &ctx,
            method,
            Some(effect),
            result.is_ok(),
            Some(duration_ms),
        );
        if let Some(r) = resolve_ms {
            terminal.set_resolve_ms(Some(r));
        }
        // Omit target IDs from attempts and `Ok(Effect::Unknown)`. Include bundle and window on
        // all other terminal records, even refusals and errors.
        if !is_ok_unknown {
            let (post_bundle, post_window) = self.resolve_audit_target(&ctx, result.as_ref().ok());
            terminal.set_window(post_window.or(pre_window));
            terminal.set_bundle(post_bundle.or(pre_bundle).as_deref());
        }
        Self::classify_terminal_audit(&mut terminal, &result);
        let terminal_res = self.write_audit_record(terminal).await;
        self.publish_activity();
        if let Err(err) = terminal_res {
            tracing::error!(
                target: "goat2_host::cua",
                audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                io_kind = ?err.kind(),
                "computer audit outcome write failed"
            );
            if method.is_effecting()
                && (effect.may_have_landed()
                    || (method == AppMethod::EndForeground && result.is_ok()))
            {
                return Err(AppError::new(
                    "computer_audit_outcome_unknown",
                    "The action may have completed but its audit record failed.",
                    Effect::Unknown,
                ));
            }
        }
        result
    }

    async fn preflight_batch(
        &self,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<(u64, AppError)>> {
        let fenced = goat2_host_screen::screen::remote_app::fence_refusals(calls);
        if fenced.is_some() {
            return fenced;
        }
        self.preflight_desktop_batch_calls(calls).await
    }

    async fn call_action_batch(
        &self,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<Result<AppReply, AppError>>> {
        // One call each gives the reason.
        if goat2_host_screen::screen::remote_app::fence_refusals(calls).is_some() {
            return None;
        }
        let _idle_call = self.idle_reclaim.enter().await;
        self.ensure_idle_reclaim_task();
        self.call_action_batch_inner(calls).await
    }

    async fn settle_action_batch(&self, ctx: &AppCallCtx) -> Option<Value> {
        let _idle_call = self.idle_reclaim.enter().await;
        self.settle_batch_window(ctx).await
    }

    async fn emergency_stop_all(&self, reason: &str) -> Vec<ThreadId> {
        CuaAppEngine::emergency_stop_all(self, reason)
            .await
            .halted_threads
    }

    async fn resume_emergency_stop(&self) -> bool {
        self.resume_from_emergency_stop()
    }

    async fn set_agent_cursor_enabled(&self, enabled: bool) -> bool {
        CuaAppEngine::set_agent_cursor_enabled(self, enabled).await
    }

    fn host_cursor_allowed(&self) -> bool {
        self.cursor_config().show_agent_cursor
    }

    fn effective_cursor_enabled(&self) -> bool {
        self.cursor_config().effective_enabled()
    }

    fn control_state(&self) -> goat2_contracts::ComputerUseControlState {
        CuaAppEngine::control_state(self)
    }

    fn set_control_state_observer(&self, observer: ControlStateObserver) {
        CuaAppEngine::set_control_state_observer(self, observer);
    }

    fn set_cursor_phases(&self, phases: ScreenCursorPhases) {
        CuaAppEngine::set_cursor_phases(self, phases);
    }

    fn attach_cursor_hub(
        self: Arc<Self>,
        hub: &Arc<crate::cursor::CursorHub>,
        phases: ScreenCursorPhases,
    ) {
        CuaAppEngine::attach_cursor_hub(&self, hub, phases);
    }

    fn finish_cursor_run(&self, run_id: &str) {
        CuaAppEngine::finish_cursor_run(self, run_id);
    }

    fn clear_thread_cursors(&self, thread_id: &str) {
        let tid = ThreadId::new(thread_id);
        self.hide_thread_cursors(&tid, CursorHideReason::Ended);
        let (cmd, forgets) = {
            let mut bridge = self
                .overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let cmd = bridge.unbind_thread(&tid);
            let forgets = bridge.drain_pending_cursor_forgets();
            (cmd, forgets)
        };
        if let Some(cmd) = cmd {
            self.send_active_overlay(cmd);
        }
        self.spawn_daemon_cursor_forgets(forgets);
        self.activity_handle().clear_thread(&tid);
        self.clear_live_targets(&tid);
    }

    async fn on_session_lock(&self, locked: bool, reasons: &[String]) {
        CuaAppEngine::on_session_lock(self, locked, reasons).await;
    }

    async fn on_turn_ended(&self, session_key: &str, turn_rank: u64, reason: TurnEndReason) {
        CuaAppEngine::on_turn_ended(self, session_key, turn_rank, reason).await;
    }

    fn invalidate_readiness(&self) {
        CuaAppEngine::invalidate_readiness(self);
    }

    fn cua_activity_state(&self) -> CuaActivityState {
        CuaAppEngine::cua_activity_state(self)
    }

    fn watch_cua_activity(&self) -> Option<tokio::sync::watch::Receiver<CuaActivityState>> {
        Some(CuaAppEngine::watch_cua_activity(self))
    }

    fn update_escape_tap_available(&self, available: bool) {
        CuaAppEngine::update_escape_tap_available(self, available);
    }

    async fn availability_diagnostic(&self, thread: &ThreadId) -> AppAvailabilityDiagnostic {
        if let Some(gated) = self.availability_gate() {
            return gated;
        }
        AppAvailabilityDiagnostic::from_readiness(&self.readiness(thread).await)
    }

    async fn availability_snapshot(&self, _thread: &ThreadId) -> AppAvailabilityDiagnostic {
        if let Some(gated) = self.availability_gate() {
            return gated;
        }
        AppAvailabilityDiagnostic::from_readiness(
            &self
                .readiness_waiting(crate::cua::status::ProbeWait::Peek)
                .await,
        )
    }

    async fn begin_cell_clipboard_copy(&self, thread: &ThreadId, cell_id: &str) -> Option<i64> {
        let mut inner = self.inner.lock().await;
        inner.cell_tracker_mut(thread, cell_id).clipboard.revoke();
        self.pasteboard.change_count()
    }

    async fn finish_cell_clipboard_copy(
        &self,
        thread: &ThreadId,
        cell_id: &str,
        before: Option<i64>,
        succeeded: bool,
    ) {
        let after = if succeeded {
            crate::cua::desktop::clipboard_owner::settle_copy(&*self.pasteboard, before).await
        } else {
            None
        };
        let mut inner = self.inner.lock().await;
        inner
            .cell_tracker_mut(thread, cell_id)
            .clipboard
            .finish_copy(before, after);
    }

    async fn cell_owns_clipboard(&self, thread: &ThreadId, cell_id: &str) -> bool {
        let now = self.pasteboard.change_count();
        let mut inner = self.inner.lock().await;
        if let Some((_, tracker)) = inner
            .cell_trackers
            .iter_mut()
            .find(|((t, c), _)| t == thread && c == cell_id)
        {
            tracker.clipboard.observe(now);
            tracker.clipboard.grants_paste()
        } else {
            false
        }
    }
}

#[cfg(test)]
pub(super) mod availability_snapshot_tests {
    #[cfg(target_os = "linux")]
    use super::super::readiness::PERMISSION_PENDING_CODE;
    use super::super::stop::{ProbeSampleCommit, ProbeSideEffects, grants_missing_for_readiness};
    use super::*;

    pub(crate) struct NoopDesk;
    #[async_trait]
    impl ApprovalDesk for NoopDesk {
        async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
            Ok(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
            None
        }
    }

    #[tokio::test]
    async fn readiness_commit_guards_invalidation_ordering_and_expiry() {
        use std::{sync::atomic::Ordering::SeqCst, time::Instant};
        let fx = |g| ProbeSideEffects {
            grants_missing: g,
            ..Default::default()
        };
        let nr = |code| AppReadiness::NotReady {
            code,
            next_step: "x",
        };
        let (clear, missing) = (fx(Some(false)), fx(Some(true)));
        let keep = fx(grants_missing_for_readiness(
            &goat2_contracts::ComputerUseReadiness::HelperUnreachable,
            true,
        ));
        let (e, t0) = (
            CuaAppEngine::new(None, None, Arc::new(NoopDesk)),
            Instant::now(),
        );
        e.grants_missing.store(true, SeqCst);
        e.invalidate_readiness();
        let ep = e.readiness_epoch();
        let c = |at, seq, r, pb, mut f: ProbeSideEffects| {
            f.preflight_blocked = pb;
            e.commit_probe_sample(at, seq, ep, r, true, f)
        };
        let unreach = || nr("computer_use_helper_unreachable");
        let revoked = || nr("computer_use_permission_missing");
        assert_eq!(
            c(t0, 99, unreach(), false, clear),
            ProbeSampleCommit::PreInvalidation
        );
        assert!(e.ready.lock().unwrap().is_none() && e.grants_missing.load(SeqCst));
        let t1 = Instant::now();
        assert!(matches!(
            c(t1, 10, unreach(), false, keep),
            ProbeSampleCommit::Accepted { .. }
        ));
        assert!(e.grants_missing.load(SeqCst));
        while Instant::now() <= t1 {
            tokio::task::yield_now().await;
        }
        let t2 = Instant::now();
        assert!(
            matches!(c(t2, 20, revoked(), false, missing), ProbeSampleCommit::Accepted { ready, .. } if ready == revoked())
        );
        for (at, seq) in [(t2, 10), (t1, 30)] {
            assert_eq!(
                c(at, seq, AppReadiness::Ready, false, clear),
                ProbeSampleCommit::Superseded(Some(revoked()))
            );
        }
        assert!(e.grants_missing.load(SeqCst));
        let exp = Instant::now()
            .checked_sub(READY_FOR + Duration::from_secs(1))
            .unwrap();
        *e.ready.lock().unwrap() = Some((exp, AppReadiness::Ready));
        assert_eq!(
            c(t2, 15, AppReadiness::Ready, false, clear),
            ProbeSampleCommit::Superseded(None)
        );
        // Two-probe interleaving: newer blocking preflight (t1, seq=20) supersedes older-preflight Ready (t2, seq=10).
        let epf = CuaAppEngine::new(None, None, Arc::new(NoopDesk));
        let blocked = || nr("windows_secure_desktop");
        let epp = epf.readiness_epoch();
        let cp = |at, seq, r, pb| {
            let fx = ProbeSideEffects {
                preflight_blocked: pb,
                ..clear
            };
            epf.commit_probe_sample(at, seq, epp, r, true, fx)
        };
        assert!(matches!(
            cp(t2, 10, AppReadiness::Ready, false),
            ProbeSampleCommit::Accepted { ready, .. } if ready == AppReadiness::Ready
        ));
        assert!(matches!(
            cp(t1, 20, blocked(), true),
            ProbeSampleCommit::Accepted { ready, .. } if ready == blocked()
        ));
        assert_eq!(epf.cached_readiness(), Some(blocked()));
        assert_eq!(
            cp(t2, 15, AppReadiness::Ready, false),
            ProbeSampleCommit::Superseded(Some(blocked()))
        );
        assert_eq!(
            cp(t1, 30, revoked(), false),
            ProbeSampleCommit::Superseded(Some(blocked()))
        );
        let e2 = CuaAppEngine::new(None, None, Arc::new(NoopDesk));
        e2.grants_missing.store(true, SeqCst);
        assert_eq!(
            e2.commit_probe_sample(
                exp,
                1,
                e2.readiness_epoch(),
                AppReadiness::Ready,
                true,
                clear,
            ),
            ProbeSampleCommit::Expired
        );
        assert!(e2.ready.lock().unwrap().is_none() && e2.grants_missing.load(SeqCst));
    }

    #[cfg(target_os = "linux")]
    async fn tick() {
        // discipline-allow: test-fixed-sleep bounded poll waiting on child probe marker file
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    #[cfg(target_os = "linux")]
    async fn wait_ready(e: &CuaAppEngine, t: &ThreadId, check_fresh: bool) {
        let dl = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < dl {
            let s = e.availability_snapshot(t).await;
            if s.available && (!check_fresh || e.cached_readiness().is_some()) {
                return;
            }
            assert!(!check_fresh || s.available, "{s:?}");
            tick().await;
        }
        panic!("probe did not settle");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn availability_snapshot_preserves_verified_ready_and_guards_invalidation() {
        use std::{
            fs,
            os::unix::{fs::PermissionsExt, net::UnixListener},
            sync::atomic::Ordering,
            time::Instant,
        };
        let dir = tempfile::Builder::new()
            .prefix("cua-av-")
            .tempdir_in("/tmp")
            .unwrap();
        let p = |n| dir.path().join(n);
        let (rt, dbus, started, gate, log) = (p("rt"), p("rt/bus"), p("s"), p("g"), p("c.jsonl"));
        fs::create_dir_all(&rt).unwrap();
        fs::set_permissions(&rt, fs::Permissions::from_mode(0o700)).unwrap();
        let _wl = UnixListener::bind(rt.join("wayland-0")).unwrap();
        let _db = UnixListener::bind(&dbus).unwrap();
        let ver = crate::cua::pin::DRIVER_VERSION;
        let script = format!(
            r#"#!/usr/bin/env python3
import json, os, select, socket, sys, time
p = sys.argv[sys.argv.index("--socket") + 1]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.bind(p); s.listen(8); s.settimeout(0.05)
try:
    while True:
        try: c, _ = s.accept()
        except socket.timeout: continue
        with c:
            d = b""
            while b"\n" not in d:
                k = c.recv(65536)
                if not k: break
                d += k
            if not d: continue
            r = json.loads(d.decode()); m = r.get("method")
            if m == "metadata": res = {{"ok": True, "result": {{"driver_version": "{ver}", "embedded": True, "pid": os.getpid()}}}}
            elif m == "list": res = {{"ok": True, "result": {{"tools": []}}}}
            elif m == "call":
                open({log:?}, "a").write(r.get("name", "") + "\n")
                if not os.path.exists({gate:?}):
                    open({started:?}, "w").write("1"); dl = time.time() + 10.0
                    while not os.path.exists({gate:?}) and time.time() < dl: select.select([], [], [], 0.02)
                sc = {{"accessibility": True, "screen_recording": True, "source": {{"attribution": "host", "embedded": True, "pid": os.getpid(), "responsible_pid": os.getpid()}}}}
                res = {{"ok": True, "result": {{"content": [{{"type": "text", "text": "ok"}}], "structuredContent": sc, "isError": False}}}}
            elif m == "shutdown": c.sendall((json.dumps({{"ok": True, "result": {{"shutdown": True}}}}) + "\n").encode()); break
            else: res = {{"ok": False, "error": "unknown"}}
            c.sendall((json.dumps(res) + "\n").encode())
finally:
    s.close()
    try: os.unlink(p)
    except FileNotFoundError: pass
"#
        );
        let exe = dir.path().join("drv");
        crate::cua::test_script::write_fake_executable(&exe, &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch), Arc::new(NoopDesk));
        let env = vec![
            ("XDG_SESSION_TYPE".into(), "wayland".into()),
            ("WAYLAND_DISPLAY".into(), "wayland-0".into()),
            ("XDG_RUNTIME_DIR".into(), rt.to_string_lossy().into_owned()),
            (
                "DBUS_SESSION_BUS_ADDRESS".into(),
                format!("unix:path={}", dbus.display()),
            ),
        ];
        let display = crate::cua::permissions::linux_display::local_display(&env).unwrap();
        let t = ThreadId::new("t");
        let exp = Instant::now()
            .checked_sub(READY_FOR + Duration::from_secs(1))
            .unwrap();
        Arc::new(crate::cua::driver::LinuxDesktop { display, env })
            .scope(async {
                let calls = || fs::read_to_string(&log).unwrap_or_default().matches("check_permissions").count();
                let wait_started = || async {
                    let dl = Instant::now() + Duration::from_secs(10);
                    while !started.exists() && Instant::now() < dl { tick().await; }
                    assert!(started.exists());
                };
                fs::write(&gate, "1").unwrap();
                assert_eq!(engine.readiness(&t).await, AppReadiness::Ready);
                fs::remove_file(&gate).unwrap();
                *engine.ready.lock().unwrap() = Some((exp, AppReadiness::Ready));
                assert!(engine.availability_snapshot(&t).await.available);
                wait_started().await;
                fs::write(&gate, "1").unwrap();
                wait_ready(&engine, &t, true).await;
                let calls_before = calls();
                fs::remove_file(&gate).unwrap();
                let _ = fs::remove_file(&started);
                *engine.ready.lock().unwrap() = Some((exp, AppReadiness::Ready));
                assert!(engine.availability_snapshot(&t).await.available);
                wait_started().await;
                engine.grants_missing.store(true, Ordering::SeqCst);
                engine.invalidate_readiness();
                assert_eq!(engine.availability_snapshot(&t).await.code, PERMISSION_PENDING_CODE);
                assert!(engine.grants_missing.load(Ordering::SeqCst));
                let full = engine.readiness(&t);
                tokio::pin!(full);
                for _ in 0..4 {
                    tokio::select! { biased; _ = &mut full => panic!(), _ = tokio::task::yield_now() => {} }
                }
                fs::write(&gate, "1").unwrap();
                assert_eq!(full.await, AppReadiness::Ready);
                assert!(calls() >= calls_before + 2 && !engine.grants_missing.load(Ordering::SeqCst));
                engine.invalidate_readiness();
                fs::remove_file(&gate).unwrap();
                let nr = AppReadiness::NotReady { code: "computer_use_permission_missing", next_step: "x" };
                *engine.ready.lock().unwrap() = Some((exp, nr));
                assert_eq!(engine.availability_snapshot(&t).await.code, PERMISSION_PENDING_CODE);
                fs::write(&gate, "1").unwrap();
                wait_ready(&engine, &t, false).await;
                // Fenced readiness never caches Ready while recovery waits on inner; Full retries, Soft fails closed.
                for wait in [crate::cua::status::ProbeWait::Full, crate::cua::status::ProbeWait::Soft] {
                    engine.record_unconfirmed_stop().await;
                    let (seq0, calls0) = (engine.ready_invalidation.lock().unwrap().commit_seq, calls());
                    let hold = engine.inner.lock().await;
                    let fut = engine.readiness_waiting(wait);
                    tokio::pin!(fut);
                    let dl = Instant::now() + Duration::from_secs(10);
                    while engine.ready_invalidation.lock().unwrap().commit_seq == seq0 && Instant::now() < dl {
                        tokio::select! { biased; _ = &mut fut => panic!(), _ = tick() => {} }
                    }
                    assert!(engine.cached_readiness().is_none() && engine.ready.lock().unwrap().is_none());
                    engine.invalidate_readiness();
                    drop(hold);
                    let res = fut.await;
                    if wait == crate::cua::status::ProbeWait::Full {
                        assert!(res == AppReadiness::Ready && !engine.is_stop_fenced() && calls() >= calls0 + 2);
                    } else {
                        assert!(matches!(res, AppReadiness::NotReady { code: "driver_stop_unconfirmed", .. }) && engine.is_stop_fenced());
                    }
                }
            })
            .await;
    }
}
