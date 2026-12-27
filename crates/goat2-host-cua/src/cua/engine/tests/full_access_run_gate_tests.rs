// Cross-platform tests for Issue #5976: `CuaAppEngine` (`BindApp`, `BringToFront`, foreground
// `FillSecret`, and `live_providers`) must honor `desk.full_access_run` / `active_run_full_access`
// on Pen-2-launched FullAccess direct human turns even when `desk.full_access` (local ancestry)
// is `false`, while keeping unattended runs, explicit `foreground_denied`, and non-FullAccess
// mock desks fail-closed.

mod full_access_run_gate {
    use super::*;
    use rmcp::ServiceExt as _;
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    #[derive(Default)]
    struct SplitFullAccessDesk {
        local_thread_full_access: std::sync::atomic::AtomicBool,
        run_full_access: std::sync::atomic::AtomicBool,
        active_run_full_access: std::sync::Mutex<Option<bool>>,
        /// `None`: as `run_full_access` (the trait's default).
        foreground_run: std::sync::Mutex<Option<bool>>,
        foreground_allowed: std::sync::atomic::AtomicBool,
        foreground_asked: std::sync::Mutex<Vec<String>>,
        foreground_denied: std::sync::atomic::AtomicBool,
        answer: std::sync::Mutex<Option<AppAnswer>>,
        person_started: std::sync::atomic::AtomicBool,
    }

    #[async_trait]
    impl ApprovalDesk for SplitFullAccessDesk {
        fn audit(&self, _: &crate::cua::audit_log::Record) -> std::io::Result<()> {
            Ok(())
        }
        async fn full_access(&self, _: &ThreadId) -> bool {
            self.local_thread_full_access
                .load(std::sync::atomic::Ordering::SeqCst)
        }
        async fn full_access_run(&self, _: &ThreadId, _: &RunId) -> bool {
            self.run_full_access
                .load(std::sync::atomic::Ordering::SeqCst)
        }
        async fn full_access_foreground_run(&self, thread: &ThreadId, run: &RunId) -> bool {
            let set = *self.foreground_run.lock().unwrap();
            match set {
                Some(allowed) => allowed,
                None => self.full_access_run(thread, run).await,
            }
        }
        async fn ask_foreground(&self, _: &ThreadId, _: &RunId, why: &str) -> Result<(), ()> {
            self.foreground_asked.lock().unwrap().push(why.to_owned());
            Ok(())
        }
        async fn foreground_allowed(&self, _: &ThreadId, _: &RunId) -> bool {
            self.foreground_allowed
                .load(std::sync::atomic::Ordering::SeqCst)
        }
        async fn active_run_full_access(&self, _: &ThreadId) -> Option<bool> {
            *self.active_run_full_access.lock().unwrap()
        }
        async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
            Ok(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
            *self.answer.lock().unwrap()
        }
        async fn foreground_denied(&self, _: &ThreadId, _: &RunId) -> bool {
            self.foreground_denied
                .load(std::sync::atomic::Ordering::SeqCst)
        }
        async fn run_active(&self, _: &ThreadId) -> bool {
            true
        }
        async fn person_started(&self, _: &ThreadId, _: &RunId) -> bool {
            self.person_started
                .load(std::sync::atomic::Ordering::SeqCst)
        }
        fn take_revocations(&self) -> Vec<(ThreadId, String)> {
            Vec::new()
        }
        async fn ask_permissions(
            &self,
            _: &ThreadId,
            _: &RunId,
            _: &str,
            _: &[&'static str],
        ) -> Result<(), ()> {
            Ok(())
        }
        async fn permissions_declined(&self, _: &ThreadId, _: &RunId) -> bool {
            false
        }
        async fn close_permissions(&self, _: &ThreadId, _: &RunId) {}
        async fn ask_resume(&self, _: &ThreadId, _: &RunId, _: i64) -> Result<(), ()> {
            Ok(())
        }
        async fn resumed(&self, _: &ThreadId, _: &RunId, _: i64) -> bool {
            false
        }
    }

    async fn spawn_in_memory_driver() -> (CuaDriver, tokio::task::JoinHandle<()>) {
        let (client_io, server_io) = tokio::io::duplex(65536);
        let server_task = tokio::spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_io);
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            loop {
                line.clear();
                let Ok(n) = reader.read_line(&mut line).await else {
                    break;
                };
                if n == 0 {
                    break;
                }
                let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
                let Some(req_id) = msg.get("id").cloned() else {
                    continue;
                };
                let reply = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "protocolVersion": "2024-11-05",
                            "capabilities": { "tools": {} },
                            "serverInfo": {
                                "name": "fake-cua-driver",
                                "version": crate::cua::pin::DRIVER_VERSION
                            }
                        }
                    }),
                    "tools/call" => {
                        let name = msg
                            .pointer("/params/name")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let structured = match name {
                            "list_apps" => json!({
                                "apps": [{
                                    "pid": 27016,
                                    "name": "Notepad",
                                    "bundle_id": "com.example.notepad",
                                    "executable": "notepad.exe"
                                }]
                            }),
                            "list_windows" => json!({
                                "windows": [{
                                    "window_id": 7001,
                                    "pid": 27016,
                                    "app_name": "Notepad",
                                    "bundle_id": "com.example.notepad",
                                    "title": "Scratchpad",
                                    "bounds": {"x": 10, "y": 10, "w": 800, "h": 600}
                                }]
                            }),
                            "bring_to_front" => json!({
                                "activated": true,
                                "window_id": 7001,
                                "pid": 27016
                            }),
                            _ => json!({ "ok": true }),
                        };
                        json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "content": [{"type": "text", "text": "ok"}],
                                "structuredContent": structured,
                                "isError": false
                            }
                        })
                    }
                    _ => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {}
                    }),
                };
                let mut bytes = serde_json::to_vec(&reply).unwrap();
                bytes.push(b'\n');
                if write_half.write_all(&bytes).await.is_err() {
                    break;
                }
                let _ = write_half.flush().await;
            }
        });
        let client = ().serve(client_io).await.expect("in-memory MCP handshake");
        let manifest = capability_manifest(
            &[admitted_app_from_id("com.example.notepad".to_owned())],
            None,
        );
        (
            CuaDriver::from_test_mcp_service(
                client,
                crate::cua::pin::DRIVER_VERSION.to_owned(),
                manifest,
            ),
            server_task,
        )
    }

    fn call_ctx(
        thread: &ThreadId,
        run: &RunId,
        binding: Option<AppBinding>,
        target_ref: Option<Value>,
    ) -> AppCallCtx {
        AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread: thread.clone(),
            run_id: run.clone(),
            turn_id: "turn-1".into(),
            cell_id: "cell-1".into(),
            call_id: 1,
            binding,
            target_ref,
            limits: AppLimits::default(),
            secret_requests: None,
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        }
    }

    #[tokio::test]
    async fn full_access_run_admits_bind_bring_to_front_secret_fill_and_live_view_without_local_ancestry()
     {
        let desk = Arc::new(SplitFullAccessDesk {
            local_thread_full_access: std::sync::atomic::AtomicBool::new(false),
            run_full_access: std::sync::atomic::AtomicBool::new(true),
            active_run_full_access: std::sync::Mutex::new(Some(true)),
            person_started: std::sync::atomic::AtomicBool::new(true),
            ..Default::default()
        });
        let (driver, server_task) = spawn_in_memory_driver().await;
        let launch_dir = tempfile::tempdir().unwrap();
        let launch = DriverLaunch {
            executable: launch_dir.path().join("in-memory-test-driver"),
            state_dir: launch_dir.path().to_path_buf(),
            helper: None,
        };
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk.clone()));
        {
            let mut inner = engine.inner.lock().await;
            inner.driver = Some(driver);
            inner.generation = 1;
            inner.admitted.insert("com.example.notepad".to_owned());
        }

        let thread = ThreadId::new("thr_remote_win_5976");
        let run = RunId::new("run_human_2");

        // 1. `screen.app({ windowId })` must bypass `app_needs_approval` when `full_access_run` is true.
        let bound = engine
            .call(
                call_ctx(&thread, &run, None, None),
                AppMethod::BindApp,
                json!({"window_id": 7001}),
            )
            .await
            .expect(
                "direct human turn on Pen-2 FullAccess thread must bind without app_needs_approval",
            );
        let target_ref = json!({
            "id": "win-7001",
            "generation": 1
        });
        let binding = AppBinding {
            pid: 27016,
            window_id: 7001,
        };
        assert_eq!(bound.value["window_id"], json!(7001));

        // 2. `app.bringToFront()` must pass the foreground gate without `foreground_not_approved`.
        let btf = engine
            .call(
                call_ctx(&thread, &run, Some(binding), Some(target_ref.clone())),
                AppMethod::BringToFront,
                json!({"settle": false}),
            )
            .await
            .expect("direct human turn on Pen-2 FullAccess thread must allow bringToFront");
        assert_eq!(btf.value["result"]["activated"], json!(true), "btf={btf:?}");

        // 3. Foreground `prepare_secret_fill_context` (`secret_fill.rs:459-469`) passes the
        //    foreground gate when `full_access_run` is true (even when `desk.full_access` is false).
        {
            let mut fg_args = Map::new();
            fg_args.insert("deliveryMode".into(), json!("foreground"));
            let mut inner = engine.inner.lock().await;
            let prep = engine
                .prepare_secret_fill_context(
                    &mut inner,
                    &call_ctx(&thread, &run, Some(binding), Some(target_ref.clone())),
                    &fg_args,
                )
                .await
                .expect(
                    "foreground secret_fill must pass foreground gate when full_access_run is true",
                );
            assert_eq!(prep.3.as_deref(), Some("foreground"));
        }

        // 4. Live frames & live control admit when `active_run_full_access == Some(true)` even
        //    though `desk.full_access() == false`.
        let live_provider = EngineLiveControlProvider(engine.clone());
        let watch = crate::cua::live_frames::PreviewFrameWatch {
            thread_id: thread.clone(),
            bundle_id: Some("com.example.notepad".into()),
            target: Some("Notepad".into()),
            ask: crate::cua::live_frames::ViewerAsk::clamped(Some(480), Some(500)),
        };
        let mask = crate::cua::private_mode::DisplayMaskPolicy::default_security(false);
        let mut snap =
            crate::cua::live_frames::LiveControlProvider::snapshot(&live_provider, &watch).await;
        snap.frames_supported = true;
        assert!(
            matches!(
                crate::cua::live_frames::frame_gate(&snap, &mask),
                crate::cua::live_frames::FrameGate::Open {
                    window_id: 7001,
                    ..
                }
            ),
            "live frames must open when active_run_full_access == Some(true)"
        );
        let control = EngineDesktopLiveControlProvider(engine.clone());
        assert!(
            crate::cua::live_control::DesktopLiveControlProvider::resolve_admitted_target(
                &control, &thread
            )
            .await
            .is_ok(),
            "live control must admit when active_run_full_access == Some(true)"
        );

        // 5. Explicit `foreground_denied` still blocks `bringToFront` even when `full_access_run` is true.
        desk.foreground_denied
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let denied_btf = engine
            .call(
                call_ctx(&thread, &run, Some(binding), Some(target_ref.clone())),
                AppMethod::BringToFront,
                json!({"settle": false}),
            )
            .await
            .expect_err("foreground_denied must block bringToFront");
        assert_eq!(denied_btf.code(), "foreground_not_approved");
        desk.foreground_denied
            .store(false, std::sync::atomic::Ordering::SeqCst);

        // 6. Flipping `run_full_access` / `active_run_full_access` to false (unattended run or
        //    untrusted steer) immediately revokes live view (with no explicit app grant) AND
        //    even after explicit app AllowOnce, `bringToFront` and foreground secret fill fail
        //    with `foreground_not_approved`.
        desk.run_full_access
            .store(false, std::sync::atomic::Ordering::SeqCst);
        *desk.active_run_full_access.lock().unwrap() = Some(false);
        let mut closed_snap =
            crate::cua::live_frames::LiveControlProvider::snapshot(&live_provider, &watch).await;
        closed_snap.frames_supported = true;
        assert_eq!(
            crate::cua::live_frames::frame_gate(&closed_snap, &mask),
            crate::cua::live_frames::FrameGate::Closed(
                goat2_contracts::PreviewFrameNoPicture::AppNotApproved
            )
        );
        let closed_ctl =
            crate::cua::live_control::DesktopLiveControlProvider::resolve_admitted_target(
                &control, &thread,
            )
            .await
            .expect_err(
                "live control must immediately revoke when active_run_full_access == Some(false)",
            );
        assert_eq!(closed_ctl.code, "not_allowed");

        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let unattended_btf = engine
            .call(
                call_ctx(&thread, &run, Some(binding), Some(target_ref.clone())),
                AppMethod::BringToFront,
                json!({"settle": false}),
            )
            .await
            .expect_err("unattended run must refuse bringToFront with foreground_not_approved");
        assert_eq!(unattended_btf.code(), "foreground_not_approved");
        {
            let mut fg_args = Map::new();
            fg_args.insert("deliveryMode".into(), json!("foreground"));
            let mut inner = engine.inner.lock().await;
            let unattended_sf = engine
                .prepare_secret_fill_context(
                    &mut inner,
                    &call_ctx(&thread, &run, Some(binding), Some(target_ref)),
                    &fg_args,
                )
                .await
                .expect_err("unattended run must refuse foreground secret_fill");
            assert_eq!(unattended_sf.code(), "foreground_not_approved");
        }

        // 7. Without explicit app answer on unattended run, `BindApp` fails with `app_needs_approval`.
        let run2 = RunId::new("run_unattended_3");
        *desk.answer.lock().unwrap() = None;
        let unattended_bind = engine
            .call(
                call_ctx(&thread, &run2, None, None),
                AppMethod::BindApp,
                json!({"window_id": 7001}),
            )
            .await
            .expect_err("unattended run without approval must return app_needs_approval");
        assert_eq!(unattended_bind.code(), "app_needs_approval");

        drop(engine);
        server_task.abort();
    }

    /// Owner 2026-12-26: a full-access run nobody typed into (a bot's, a child's, a scheduled one) takes
    /// the foreground without a card. A saved secret there still waits for the person.
    #[tokio::test]
    async fn an_unattended_full_access_run_takes_the_foreground_but_a_secret_there_asks() {
        use std::sync::atomic::Ordering::SeqCst;
        let desk = Arc::new(SplitFullAccessDesk::default());
        *desk.foreground_run.lock().unwrap() = Some(true);
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let (driver, server_task) = spawn_in_memory_driver().await;
        let launch_dir = tempfile::tempdir().unwrap();
        let launch = DriverLaunch {
            executable: launch_dir.path().join("in-memory-test-driver"),
            state_dir: launch_dir.path().to_path_buf(),
            helper: None,
        };
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk.clone()));
        {
            let mut inner = engine.inner.lock().await;
            inner.driver = Some(driver);
            inner.generation = 1;
            inner.admitted.insert("com.example.notepad".to_owned());
        }
        let thread = ThreadId::new("thr_bot_child");
        let run = RunId::new("run_bot_child");
        engine
            .call(
                call_ctx(&thread, &run, None, None),
                AppMethod::BindApp,
                json!({"window_id": 7001}),
            )
            .await
            .expect("bind");
        let bound = || {
            let binding = AppBinding {
                pid: 27016,
                window_id: 7001,
            };
            let target = json!({"id": "win-7001", "generation": 1});
            call_ctx(&thread, &run, Some(binding), Some(target))
        };
        let front = || engine.call(bound(), AppMethod::BringToFront, json!({"settle": false}));
        let secret_with = async |args: Value| {
            let args = args.as_object().cloned().unwrap();
            let mut inner = engine.inner.lock().await;
            engine
                .prepare_secret_fill_context(&mut inner, &bound(), &args)
                .await
        };
        let secret = || secret_with(json!({"deliveryMode": "foreground"}));
        // `app.fillSecret` and `app.fillLogin` name no delivery mode.
        let plain_secret = || secret_with(json!({}));
        plain_secret().await.expect("a background fill needs no foreground");
        front().await.expect("no card for the foreground");
        engine
            .call(bound(), AppMethod::EndForeground, json!({}))
            .await
            .expect("end");
        front().await.expect("and again after endForeground");

        // The secret asks by itself: `computer_use.request` answers "granted" in this run.
        let refused = secret().await.expect_err("a secret needs the person");
        assert_eq!(refused.code(), "foreground_not_approved");
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 1);
        // The run raised that window itself, and endForeground leaves it in front.
        let raised = plain_secret().await.expect_err("raised without a person");
        assert_eq!(raised.code(), "foreground_not_approved");
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 2);
        // So does any other run that finds the window in front.
        let args = Map::new();
        let mut other = bound();
        other.thread = ThreadId::new("thr_other_child");
        other.run_id = RunId::new("run_other_child");
        engine
            .call(
                call_ctx(&other.thread, &other.run_id, None, None),
                AppMethod::BindApp,
                json!({"window_id": 7001}),
            )
            .await
            .expect("bind in the other thread");
        {
            let mut inner = engine.inner.lock().await;
            let refused = engine
                .prepare_secret_fill_context(&mut inner, &other, &args)
                .await
                .expect_err("raised by another run");
            assert_eq!(refused.code(), "foreground_not_approved");
        }
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 3);
        // The earlier endForeground gave up no approval, so the person's answer now counts.
        desk.foreground_allowed.store(true, SeqCst);
        secret().await.expect("approved by the person");
        plain_secret().await.expect("approved by the person");
        // Giving up that approval holds for the rest of the run, for the secret only.
        engine
            .call(bound(), AppMethod::EndForeground, json!({}))
            .await
            .expect("end");
        let ended = secret().await.expect_err("the approval was given up");
        assert_eq!(ended.code(), "foreground_not_approved");
        assert!(format!("{ended:?}").contains("gave up"), "{ended:?}");
        front().await.expect("full access keeps the foreground");
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 3);

        // A Decline beats full access for both, and nothing asks again.
        desk.foreground_allowed.store(false, SeqCst);
        desk.foreground_denied.store(true, SeqCst);
        assert_eq!(
            front().await.expect_err("declined").code(),
            "foreground_not_approved"
        );
        assert_eq!(
            secret().await.expect_err("declined").code(),
            "foreground_not_approved"
        );
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 3);
        desk.foreground_denied.store(false, SeqCst);

        // A person's own full-access run may fill the window whoever raised it.
        desk.run_full_access.store(true, SeqCst);
        plain_secret().await.expect("a person's run");
        desk.run_full_access.store(false, SeqCst);

        // A lower mode asks, and the engine opens no card of its own there.
        *desk.foreground_run.lock().unwrap() = Some(false);
        assert_eq!(
            front().await.expect_err("lower mode").code(),
            "foreground_not_approved"
        );
        assert_eq!(
            secret().await.expect_err("lower mode").code(),
            "foreground_not_approved"
        );
        assert_eq!(
            plain_secret().await.expect_err("raised without a person").code(),
            "foreground_not_approved"
        );
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 3);
        // There endForeground gives the foreground up for the run, also before an approval comes.
        let lower = || {
            let mut ctx = bound();
            ctx.run_id = RunId::new("run_lower_mode");
            ctx
        };
        engine
            .call(lower(), AppMethod::EndForeground, json!({}))
            .await
            .expect("end");
        desk.foreground_allowed.store(true, SeqCst);
        let given_up = engine
            .call(lower(), AppMethod::BringToFront, json!({"settle": false}))
            .await
            .expect_err("given up");
        assert_eq!(given_up.code(), "foreground_not_approved");
        // Raised to full access afterwards, that run gets no card that could not help it.
        desk.foreground_allowed.store(false, SeqCst);
        *desk.foreground_run.lock().unwrap() = Some(true);
        {
            let mut inner = engine.inner.lock().await;
            let refused = engine
                .prepare_secret_fill_context(&mut inner, &lower(), &Map::new())
                .await
                .expect_err("given up");
            assert!(format!("{refused:?}").contains("gave up"), "{refused:?}");
        }
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 3);
        drop(engine);
        server_task.abort();
    }

    #[tokio::test]
    async fn default_approval_desk_full_access_run_stays_fail_closed_when_full_access_is_false() {
        let desk = Arc::new(Desk::default());
        assert!(!desk.full_access(&ThreadId::new("t")).await);
        assert!(
            desk.person_started(&ThreadId::new("t"), &RunId::new("r"))
                .await
        );
        assert!(
            !desk
                .full_access_run(&ThreadId::new("t"), &RunId::new("r"))
                .await,
            "default ApprovalDesk::full_access_run must require full_access() == true"
        );
    }
}
