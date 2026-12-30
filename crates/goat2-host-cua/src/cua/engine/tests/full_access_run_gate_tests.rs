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

    async fn spawn_engine(
        desk: Arc<SplitFullAccessDesk>,
    ) -> (
        Arc<CuaAppEngine>,
        tempfile::TempDir,
        tokio::task::JoinHandle<()>,
    ) {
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
                        "jsonrpc": "2.0", "id": req_id,
                        "result": {"protocolVersion": "2024-11-05", "capabilities": { "tools": {} }, "serverInfo": {"name": "fake-cua-driver", "version": crate::cua::pin::DRIVER_VERSION}}
                    }),
                    "tools/call" => {
                        let structured = match msg
                            .pointer("/params/name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                        {
                            "list_apps" => {
                                json!({"apps": [{"pid": 27016, "name": "Notepad", "bundle_id": "com.example.notepad", "executable": "notepad.exe"}]})
                            }
                            "list_windows" => {
                                json!({"windows": [{"window_id": 7001, "pid": 27016, "app_name": "Notepad", "bundle_id": "com.example.notepad", "title": "Scratchpad", "bounds": {"x": 10, "y": 10, "w": 800, "h": 600}}]})
                            }
                            "bring_to_front" => {
                                json!({"landed_on_target": true, "target_hwnd": "0x1b59", "now_fg_hwnd": "0x1b59"})
                            }
                            _ => json!({"ok": true}),
                        };
                        json!({"jsonrpc": "2.0", "id": req_id, "result": {"content": [{"type": "text", "text": "ok"}], "structuredContent": structured, "isError": false}})
                    }
                    _ => json!({"jsonrpc": "2.0", "id": req_id, "result": {}}),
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
        let driver = CuaDriver::from_test_mcp_service(
            client,
            crate::cua::pin::DRIVER_VERSION.to_owned(),
            manifest,
        );
        let launch_dir = tempfile::tempdir().unwrap();
        let launch = DriverLaunch {
            executable: launch_dir.path().join("in-memory-test-driver"),
            state_dir: launch_dir.path().to_path_buf(),
            helper: None,
        };
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
        {
            let mut inner = engine.inner.lock().await;
            inner.driver = Some(driver);
            inner.generation = 1;
            inner.admitted.insert("com.example.notepad".to_owned());
        }
        (engine, launch_dir, server_task)
    }

    fn call_ctx(
        thread: &ThreadId,
        run: &RunId,
        binding: Option<AppBinding>,
        target_ref: Option<Value>,
    ) -> AppCallCtx {
        let mut c = ctx(binding, target_ref);
        c.thread = thread.clone();
        c.run_id = run.clone();
        c
    }

    #[tokio::test]
    async fn full_access_run_admits_bind_bring_to_front_secret_fill_and_live_view_without_local_ancestry()
     {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        let desk = Arc::new(SplitFullAccessDesk {
            local_thread_full_access: AtomicBool::new(false),
            run_full_access: AtomicBool::new(true),
            active_run_full_access: std::sync::Mutex::new(Some(true)),
            person_started: AtomicBool::new(true),
            ..Default::default()
        });
        let (engine, _dir, server_task) = spawn_engine(desk.clone()).await;

        let thread = ThreadId::new("thr_remote_win_5976");
        let run = RunId::new("run_human_2");
        let bound = engine
            .call(
                call_ctx(&thread, &run, None, None),
                AppMethod::BindApp,
                json!({"window_id": 7001}),
            )
            .await
            .expect("bind");
        assert_eq!(bound.value["window_id"], json!(7001));
        let binding = AppBinding {
            pid: 27016,
            window_id: 7001,
        };
        let target_ref = json!({"id": "win-7001", "generation": 1});

        // 2. bringToFront & 3. foreground secret_fill pass when full_access_run is true.
        let btf = engine
            .call(
                call_ctx(&thread, &run, Some(binding), Some(target_ref.clone())),
                AppMethod::BringToFront,
                json!({"settle": false}),
            )
            .await
            .expect("btf");
        assert_eq!(btf.value["result"]["activated"], json!(true));
        assert_eq!(engine.inner.lock().await.foreground_window_leases.len(), 1);
        {
            let fg_args = Map::from_iter([("deliveryMode".into(), json!("foreground"))]);
            let mut inner = engine.inner.lock().await;
            let prep = engine
                .prepare_secret_fill_context(
                    &mut inner,
                    &call_ctx(&thread, &run, Some(binding), Some(target_ref.clone())),
                    &fg_args,
                )
                .await
                .expect("fg secret_fill");
            assert_eq!(prep.3.as_deref(), Some("foreground"));
        }

        // 4. Live frames & live control admit when active_run_full_access == Some(true).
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
        assert!(matches!(
            crate::cua::live_frames::frame_gate(&snap, &mask),
            crate::cua::live_frames::FrameGate::Open {
                window_id: 7001,
                ..
            }
        ));
        let control = EngineDesktopLiveControlProvider(engine.clone());
        assert!(
            crate::cua::live_control::DesktopLiveControlProvider::resolve_admitted_target(
                &control, &thread
            )
            .await
            .is_ok()
        );

        // 5. Explicit foreground_denied blocks bringToFront.
        desk.foreground_denied.store(true, SeqCst);
        assert_eq!(
            engine
                .call(
                    call_ctx(&thread, &run, Some(binding), Some(target_ref.clone())),
                    AppMethod::BringToFront,
                    json!({"settle": false})
                )
                .await
                .unwrap_err()
                .code(),
            "foreground_not_approved"
        );
        desk.foreground_denied.store(false, SeqCst);

        // 6. Flipping run_full_access / active_run_full_access to false revokes live view, bringToFront, and fg secret fill.
        desk.run_full_access.store(false, SeqCst);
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
        assert_eq!(
            crate::cua::live_control::DesktopLiveControlProvider::resolve_admitted_target(
                &control, &thread
            )
            .await
            .unwrap_err()
            .code,
            "not_allowed"
        );

        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        assert_eq!(
            engine
                .call(
                    call_ctx(&thread, &run, Some(binding), Some(target_ref.clone())),
                    AppMethod::BringToFront,
                    json!({"settle": false})
                )
                .await
                .unwrap_err()
                .code(),
            "foreground_not_approved"
        );
        {
            let fg_args = Map::from_iter([("deliveryMode".into(), json!("foreground"))]);
            let mut inner = engine.inner.lock().await;
            assert_eq!(
                engine
                    .prepare_secret_fill_context(
                        &mut inner,
                        &call_ctx(&thread, &run, Some(binding), Some(target_ref)),
                        &fg_args
                    )
                    .await
                    .unwrap_err()
                    .code(),
                "foreground_not_approved"
            );
        }

        // 7. Without explicit app answer on unattended run, BindApp fails with app_needs_approval.
        *desk.answer.lock().unwrap() = None;
        assert_eq!(
            engine
                .call(
                    call_ctx(&thread, &RunId::new("run_unattended_3"), None, None),
                    AppMethod::BindApp,
                    json!({"window_id": 7001})
                )
                .await
                .unwrap_err()
                .code(),
            "app_needs_approval"
        );

        drop(engine);
        server_task.abort();
    }

    /// Owner 2026-12-26: a full-access run nobody typed into takes the foreground without a card;
    /// a saved secret there still waits for the person.
    #[tokio::test]
    async fn an_unattended_full_access_run_takes_the_foreground_but_a_secret_there_asks() {
        use std::sync::atomic::Ordering::SeqCst;
        let desk = Arc::new(SplitFullAccessDesk::default());
        *desk.foreground_run.lock().unwrap() = Some(true);
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let (engine, _dir, server_task) = spawn_engine(desk.clone()).await;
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
            call_ctx(
                &thread,
                &run,
                Some(AppBinding {
                    pid: 27016,
                    window_id: 7001,
                }),
                Some(json!({"id": "win-7001", "generation": 1})),
            )
        };
        let front = || engine.call(bound(), AppMethod::BringToFront, json!({"settle": false}));
        let secret_with = async |args: Value| {
            let mut inner = engine.inner.lock().await;
            engine
                .prepare_secret_fill_context(&mut inner, &bound(), args.as_object().unwrap())
                .await
        };
        let secret = || secret_with(json!({"deliveryMode": "foreground"}));
        let plain_secret = || secret_with(json!({}));

        plain_secret()
            .await
            .expect("background fill needs no foreground");
        front().await.expect("no card for foreground");
        engine
            .call(bound(), AppMethod::EndForeground, json!({}))
            .await
            .expect("end");
        front().await.expect("and again after endForeground");

        assert_eq!(
            secret().await.unwrap_err().code(),
            "foreground_not_approved"
        );
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 1);
        assert_eq!(
            plain_secret().await.unwrap_err().code(),
            "foreground_not_approved"
        );
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 2);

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
            .expect("bind other");
        {
            let mut inner = engine.inner.lock().await;
            assert_eq!(
                engine
                    .prepare_secret_fill_context(&mut inner, &other, &Map::new())
                    .await
                    .unwrap_err()
                    .code(),
                "foreground_not_approved"
            );
        }
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 3);

        desk.foreground_allowed.store(true, SeqCst);
        secret().await.expect("approved");
        plain_secret().await.expect("approved");
        engine
            .call(bound(), AppMethod::EndForeground, json!({}))
            .await
            .expect("end");
        let ended = secret().await.unwrap_err();
        assert_eq!(ended.code(), "foreground_not_approved");
        assert!(format!("{ended:?}").contains("gave up"), "{ended:?}");
        front().await.expect("full access keeps foreground");
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 3);

        desk.foreground_allowed.store(false, SeqCst);
        desk.foreground_denied.store(true, SeqCst);
        assert_eq!(front().await.unwrap_err().code(), "foreground_not_approved");
        assert_eq!(
            secret().await.unwrap_err().code(),
            "foreground_not_approved"
        );
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 3);
        desk.foreground_denied.store(false, SeqCst);

        desk.run_full_access.store(true, SeqCst);
        plain_secret().await.expect("person's run");
        desk.run_full_access.store(false, SeqCst);

        *desk.foreground_run.lock().unwrap() = Some(false);
        assert_eq!(front().await.unwrap_err().code(), "foreground_not_approved");
        assert_eq!(
            secret().await.unwrap_err().code(),
            "foreground_not_approved"
        );
        assert_eq!(
            plain_secret().await.unwrap_err().code(),
            "foreground_not_approved"
        );
        assert_eq!(desk.foreground_asked.lock().unwrap().len(), 3);

        let lower = || {
            let mut c = bound();
            c.run_id = RunId::new("run_lower_mode");
            c
        };
        engine
            .call(lower(), AppMethod::EndForeground, json!({}))
            .await
            .expect("end");
        desk.foreground_allowed.store(true, SeqCst);
        assert_eq!(
            engine
                .call(lower(), AppMethod::BringToFront, json!({"settle": false}))
                .await
                .unwrap_err()
                .code(),
            "foreground_not_approved"
        );
        desk.foreground_allowed.store(false, SeqCst);
        *desk.foreground_run.lock().unwrap() = Some(true);
        {
            let mut inner = engine.inner.lock().await;
            let refused = engine
                .prepare_secret_fill_context(&mut inner, &lower(), &Map::new())
                .await
                .unwrap_err();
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
