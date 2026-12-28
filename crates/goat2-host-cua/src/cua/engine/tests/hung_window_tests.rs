/// A window whose app stopped taking messages is refused before the driver works on it.
#[cfg(windows)]
mod hung_window {
    use super::*;
    use crate::cua::window_liveness::test_window::{Answers, TestWindow};
    use rmcp::ServiceExt as _;
    use std::sync::Mutex;
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    /// A driver that, like a real one in a call to a hung app, never answers for "hung".
    async fn driver_stuck_on(hung: u64) -> (CuaDriver, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_io);
            let mut lines = BufReader::new(read_half).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                let Some(id) = message.get("id") else {
                    continue;
                };
                let result = if message["method"] == "initialize" {
                    json!({
                        "protocolVersion": "2024-11-05",
                        "capabilities": {"tools": {}},
                        "serverInfo": {
                            "name": "fake-cua-driver",
                            "version": crate::cua::pin::DRIVER_VERSION,
                        },
                    })
                } else {
                    let tool = message["params"]["name"].as_str().unwrap_or_default();
                    seen.lock().unwrap().push(tool.to_owned());
                    if message["params"]["arguments"]["window_id"] == json!(hung) {
                        continue;
                    }
                    json!({
                        "content": [{"type": "text", "text": "ok"}],
                        "structuredContent": {"ok": true},
                        "isError": false,
                    })
                };
                let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                let line = format!("{reply}\n");
                if write_half.write_all(line.as_bytes()).await.is_err() {
                    return;
                }
            }
        });
        let client = ().serve(client_io).await.expect("in-memory MCP handshake");
        let app = admitted_app_from_id("com.example.notepad".to_owned());
        let driver = CuaDriver::from_test_mcp_service(
            client,
            crate::cua::pin::DRIVER_VERSION.to_owned(),
            capability_manifest(&[app], None),
        );
        (driver, asked)
    }

    fn in_seconds(seconds: u64) -> tokio::time::Instant {
        tokio::time::Instant::now() + Duration::from_secs(seconds)
    }

    #[tokio::test]
    async fn reads_and_inputs_to_a_hung_window_fail_fast_and_never_reach_the_driver() {
        let window = TestWindow::open(Answers::Never);
        let (driver, asked) = driver_stuck_on(window.id).await;
        let target = json!({"pid": 27016, "window_id": window.id});
        let typed = json!({"target": {"kind": "window", "pid": 27016, "window_id": window.id}});
        for (tool, target) in [
            ("get_window_state", &target),
            ("click", &target),
            ("press_key", &typed),
        ] {
            let started = std::time::Instant::now();
            let reply = driver
                .call_envelope(tool, target.clone(), in_seconds(8))
                .await;
            let took = started.elapsed();
            let error = driver_error(&reply.envelope, Some(tool), Some(target)).expect(tool);
            assert_eq!(error.code, "window_not_responding", "{tool}");
            assert!(!error.effect_started, "{tool}");
            assert!(took < Duration::from_secs(5), "{tool} took {took:?}");
        }
        assert!(asked.lock().unwrap().is_empty(), "the driver was asked");
    }

    #[tokio::test]
    async fn a_window_that_answers_reaches_the_driver() {
        let window = TestWindow::open(Answers::Always);
        let (driver, asked) = driver_stuck_on(0).await;
        let target = json!({"pid": 27016, "window_id": window.id});
        let reply = driver
            .call_envelope("get_window_state", target, in_seconds(8))
            .await;
        assert_eq!(reply.envelope["status"], "settled", "{}", reply.envelope);
        assert_eq!(*asked.lock().unwrap(), ["get_window_state"]);
    }

    #[tokio::test]
    async fn a_stop_does_not_wait_for_the_window() {
        let window = TestWindow::open(Answers::Never);
        let (driver, asked) = driver_stuck_on(window.id).await;
        let mut stop = driver.kill_handle();
        let target = json!({"pid": 27016, "window_id": window.id});
        let started = std::time::Instant::now();
        // The call is polled first, so it already waits for the window when the stop comes.
        let (reply, ()) = tokio::join!(
            driver.call_envelope("click", target, in_seconds(30)),
            async { stop.kill_now() }
        );
        let took = started.elapsed();
        assert!(took < window_liveness::REFUSE_AFTER, "{took:?}");
        assert_eq!(reply.envelope["error"]["transportLost"], true);
        assert!(asked.lock().unwrap().is_empty(), "the driver was asked");
    }

    /// An engine with this driver whose thread is bound to the window, and a call on it.
    async fn engine_bound_to(
        window_id: u64,
        driver: CuaDriver,
        dir: &std::path::Path,
    ) -> (Arc<CuaAppEngine>, AppCallCtx) {
        let launch = DriverLaunch {
            executable: dir.join("in-memory-test-driver"),
            state_dir: dir.to_path_buf(),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        desk.full_access
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
        let thread = ThreadId::new("thr_hung");
        {
            let mut inner = engine.inner.lock().await;
            inner.driver = Some(driver);
            inner.generation = 1;
            let app = "com.example.notepad".to_owned();
            inner.admitted.insert(app.clone());
            // As binding leaves it. A window of this process itself cannot be bound.
            let window = (thread.clone(), 27016, window_id);
            inner.bindings.insert(window, (app.clone(), Some(app)));
        }
        let ctx = AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread,
            run_id: RunId::new("run_hung"),
            turn_id: "turn-1".into(),
            cell_id: "cell-1".into(),
            call_id: 1,
            binding: Some(AppBinding {
                pid: 27016,
                window_id,
            }),
            target_ref: Some(json!({"id": "target-1", "surfaceGeneration": 1})),
            limits: AppLimits::default(),
            secret_requests: None,
            deadline: in_seconds(30),
        };
        (engine, ctx)
    }

    /// Through the engine: the agent gets a refusal it can go on from, and the input was never sent.
    #[tokio::test]
    async fn an_input_to_a_hung_window_is_refused_through_the_engine() {
        let window = TestWindow::open(Answers::Never);
        let (driver, asked) = driver_stuck_on(window.id).await;
        let dir = tempfile::tempdir().unwrap();
        let (engine, ctx) = engine_bound_to(window.id, driver, dir.path()).await;
        let reply = engine
            .call(ctx, AppMethod::PressKey, json!({"key": "a"}))
            .await
            .expect("a refusal the cell can go on from");
        assert_eq!(reply.value["category"], "refused", "{}", reply.value);
        assert!(reply.value.to_string().contains("window_not_responding"));
        assert_eq!(reply.effect, Effect::NotSent);
        let asked = asked.lock().unwrap();
        assert!(!asked.iter().any(|tool| tool == "press_key"), "{asked:?}");
    }

    /// The driver can end while the input waits for the window, without a person's stop. The input ends there too.
    #[tokio::test]
    async fn an_input_ends_when_its_driver_does_while_it_waits_for_the_window() {
        let window = TestWindow::open(Answers::Never);
        let (driver, asked) = driver_stuck_on(window.id).await;
        let mut stop = driver.kill_handle();
        let dir = tempfile::tempdir().unwrap();
        let (engine, ctx) = engine_bound_to(window.id, driver, dir.path()).await;
        let (reply, ()) = tokio::join!(
            engine.call(ctx, AppMethod::PressKey, json!({"key": "a"})),
            async {
                let mut tick = tokio::time::interval(window_liveness::PROBE);
                tick.tick().await;
                tick.tick().await;
                stop.kill_now();
            }
        );
        let error = reply.expect_err("no driver is left to send it");
        assert_eq!(error.code(), "driver_unavailable", "{error:?}");
        assert_eq!(error.effect(), Effect::NotSent);
        let asked = asked.lock().unwrap();
        assert!(!asked.iter().any(|tool| tool == "press_key"), "{asked:?}");
    }
}
