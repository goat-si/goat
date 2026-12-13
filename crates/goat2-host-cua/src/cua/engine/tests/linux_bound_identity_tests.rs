// #5789: a Linux window bound by id or name is admitted by its process's executable, so its tree reads; the
// identity fails closed. The fake driver answers as the pinned Linux driver 0.73.1-goat.12 did in a live run
// (Xvfb, AT-SPI, a GTK3 window): list_apps rows name no bundle id or executable, a pid-filtered listing and a read
// are refused (bounded_resource_outside_manifest) until the capability manifest lists the process's executable,
// and the read then answers the recorded tree.

#[cfg(target_os = "linux")]
const LINUX_DRIVER_HANDLERS: &str = r#"
        if name in ("list_apps", "list_windows", "get_window_state"):
            cfg = json.load(open("@CFG@"))
            wpid = cfg.get("pid") or os.getpid()
            def start_of(p):
                st = open("/proc/%d/stat" % p).read()
                return st[st.rindex(")") + 2:].split()[19]
            def manifest_admits():
                path = os.environ.get("CUA_DRIVER_CAPABILITY_MANIFEST_FILE") or "capability-manifest.yaml"
                return ("executable: " + json.dumps(os.readlink("/proc/%d/exe" % wpid))) in open(path).read()
            def refusal(what):
                message = "protected resource is outside the capability manifest: " + what + " is outside the capability manifest"
                return err_result({"disposition": {"delivery": "not_delivered", "retry": "safe"}, "refusal": {"code": "bounded_resource_outside_manifest", "message": message}, "status": "refused"}, message)
            instance = cfg.get("process_instance", "auto")
            if instance == "auto":
                instance = start_of(wpid)
            if name == "list_apps":
                row = {"pid": wpid, "name": cfg.get("row_name", "python3"), "running": True, "active": False}
                if instance is not None:
                    row["process_instance"] = instance
                send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [row]})})
            elif name == "list_windows" and "pid" in args and not manifest_admits():
                send({"jsonrpc": "2.0", "id": req_id, "result": refusal("desktop application pid %d" % wpid)})
            elif name == "list_windows":
                win = {"pid": wpid, "window_id": 2097155, "title": "QA Screen Fixture", "app_name": cfg.get("app_name", "Fixture.py"), "is_on_screen": True, "z_index": 0, "x": 0, "y": 0, "width": 420, "height": 200, "bounds": {"x": 0, "y": 0, "width": 420, "height": 200}}
                if instance is not None:
                    win["process_instance"] = instance
                send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [win]})})
            elif cfg.get("refuse_reads") or not manifest_admits():
                send({"jsonrpc": "2.0", "id": req_id, "result": refusal("desktop pid %d window 2097155" % wpid)})
            else:
                tree = "- frame = \"QA Screen Fixture\"\n    - label = \"qa-label-7f3a91\"\n    - [0] push button \"Press me\" [actions=[click]]\n"
                state = {"app_name": "Fixture.py", "bounds_complete": True, "coordinate_frame": "window", "element_count": 1, "elements": [{"actions": ["click"], "depth": 2, "element_index": 0, "element_token": "s00000001:0", "enabled": True, "frame": {"h": 34, "w": 420, "x": 0, "y": 166}, "label": "Press me", "role": "push button"}], "elements_complete": True, "observation_complete": False, "observation_incomplete_reasons": [{"detail": "not_asserted", "kind": "unknown"}], "observations": [{"depth": 0, "label": "QA Screen Fixture", "role": "frame"}, {"depth": 2, "label": "qa-label-7f3a91", "role": "label"}], "pid": wpid, "process_instance": instance, "returned_element_count": 1, "snapshot_id": "s00000001", "timeout_ms": 2000, "total_element_count": 1, "tree_format": "both", "tree_markdown": tree, "truncated": False, "ui_tree_revision": 1797117043227646, "window_bounds": {"height": 200, "width": 420, "x": 0, "y": 0}, "window_id": 2097155, "window_title": "QA Screen Fixture"}
                send({"jsonrpc": "2.0", "id": req_id, "result": ok_result(state, [{"type": "text", "text": "window_id=2097155 pid=%d elements=1 snapshot_id=s00000001\n\n%s" % (wpid, tree)}])})
            handled = True
"#;

/// Keep the window owner alive independently of any driver restart during admission.
#[cfg(target_os = "linux")]
struct WindowOwner(std::process::Child);

#[cfg(target_os = "linux")]
impl Drop for WindowOwner {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(target_os = "linux")]
struct LinuxDriver {
    _dir: tempfile::TempDir,
    _owner: Option<WindowOwner>,
    log: std::path::PathBuf,
    engine: CuaAppEngine,
    desk: Arc<Desk>,
}

#[cfg(target_os = "linux")]
impl LinuxDriver {
    async fn start(mut cfg: Value, answer: Option<AppAnswer>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let owner = cfg.get("pid").is_none().then(|| {
            WindowOwner(std::process::Command::new("/bin/sleep").arg("120").spawn().unwrap())
        });
        if let Some(owner) = &owner {
            cfg["pid"] = json!(owner.0.id());
        }
        let log = dir.path().join("calls.jsonl");
        let cfg_path = dir.path().join("linux-driver.json");
        std::fs::write(&cfg_path, cfg.to_string()).unwrap();
        let handlers = LINUX_DRIVER_HANDLERS.replace("@CFG@", &cfg_path.display().to_string());
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &handlers);
        let exe = write_fake_mcp_executable(dir.path(), "linux-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = answer;
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
        Self { _dir: dir, _owner: owner, log, engine, desk }
    }

    async fn bind(&self, args: Value) -> Result<AppReply, AppError> {
        wait_fake_driver_startup(
            &self.log,
            self.engine.call(startup_ctx(), AppMethod::BindApp, args),
        )
        .await
    }

    /// Bind already waited for initialization. Only a restart produces another ready marker.
    async fn observe(&self, pid: i64) -> Result<AppReply, AppError> {
        let target = json!({"id": "t1", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1});
        let mut at = startup_ctx_from(ctx(
            Some(AppBinding {
                pid,
                window_id: 2_097_155,
            }),
            Some(target),
        ));
        at.call_id = 2;
        let (hot_reload, generation) = {
            let inner = self.engine.inner.lock().await;
            let driver = inner.driver.as_ref().expect("running driver after bind");
            (driver.supports_manifest_hot_reload(), inner.generation)
        };
        let observe = self.engine.call(at, AppMethod::GetWindowState, json!({}));
        if !hot_reload {
            return wait_fake_driver_startup(&self.log, observe).await;
        }
        let result = observe.await;
        assert_eq!(
            self.engine.inner.lock().await.generation,
            generation,
            "manifest hot reload must keep the bound driver running"
        );
        result
    }

    async fn admitted(&self) -> HashSet<String> {
        self.engine.inner.lock().await.admitted.iter().cloned().collect()
    }
}

/// The bound pid and the executable of the process that owns the listed window.
#[cfg(target_os = "linux")]
fn listed_window_executable(reply: &AppReply) -> (i64, String) {
    let pid = reply.value["binding"]["pid"].as_i64().unwrap();
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).unwrap();
    (pid, exe.to_str().unwrap().to_owned())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_bound_window_reads_its_tree_by_window_id_and_by_name() {
    for args in [
        json!({"window_id": 2_097_155}),
        json!({"name": "python3", "window_id": 2_097_155}),
        json!({"name": "Fixture.py", "window_id": 2_097_155}),
    ] {
        let driver = LinuxDriver::start(json!({}), Some(AppAnswer::AllowOnce)).await;
        let bound = driver.bind(args.clone()).await.expect("bind_app");
        let (pid, exe) = listed_window_executable(&bound);
        let observed = driver.observe(pid).await.unwrap_or_else(|e| panic!("observe after {args}: {e:?}"));
        assert!(
            observed.value.to_string().contains("qa-label-7f3a91"),
            "{args}: {}",
            observed.value
        );
        assert_eq!(driver.admitted().await, HashSet::from([exe]), "{args}");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_bind_by_a_unique_name_lists_every_window_before_the_app_is_admitted() {
    let driver = LinuxDriver::start(json!({"row_name": "qafixture"}), Some(AppAnswer::AllowOnce)).await;
    let bound = driver
        .bind(json!({"name": "qafixture", "window_id": 2_097_155}))
        .await
        .expect("bind_app");
    let (pid, _) = listed_window_executable(&bound);
    let observed = driver.observe(pid).await.expect("observe");
    assert!(observed.value.to_string().contains("qa-label-7f3a91"));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_bind_fails_closed_for_goat_protected_apps_and_unproven_processes() {
    let host = u64::from(std::process::id());
    for (cfg, args, code) in [
        // This host process (the GOAT desktop above it is refused the same way).
        (json!({"pid": host}), json!({"window_id": 2_097_155}), "app_excluded"),
        // A protected app the driver names, under a generic interpreter.
        (json!({"row_name": "keepassxc"}), json!({"window_id": 2_097_155}), "app_excluded"),
        (json!({"app_name": "KeePassXC"}), json!({"name": "python3", "window_id": 2_097_155}), "app_excluded"),
        // The listed process start does not match the process now holding the pid.
        (json!({"process_instance": "1"}), json!({"window_id": 2_097_155}), "stale_reference"),
        // No start label to pin the process.
        (json!({"process_instance": null}), json!({"window_id": 2_097_155}), "unsupported"),
    ] {
        let driver = LinuxDriver::start(cfg.clone(), Some(AppAnswer::AllowOnce)).await;
        let error = driver.bind(args).await.expect_err(&cfg.to_string());
        assert_eq!(error.code(), code, "{cfg}");
        assert!(error.nothing_sent(), "{cfg}");
        assert!(driver.admitted().await.is_empty(), "{cfg}: nothing admitted");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_bind_asks_approval_for_the_executable_and_honours_a_denial() {
    let driver = LinuxDriver::start(json!({}), None).await;
    let args = json!({"name": "python3", "window_id": 2_097_155});
    let waiting = driver.bind(args.clone()).await.expect_err("no answer yet");
    assert!(waiting.nothing_sent(), "{waiting:?}");
    let asked = driver.desk.asked.lock().unwrap().clone();
    let program = std::fs::canonicalize("/bin/sleep").unwrap();
    assert_eq!(asked, [program.to_str().unwrap()], "the person is asked about the program, never the cell's name");
    *driver.desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
    // The driver from the first bind is still running: no new start to wait for.
    let denied = driver
        .engine
        .call(startup_ctx(), AppMethod::BindApp, args)
        .await
        .expect_err("denied");
    assert_eq!(denied.code(), "app_denied");
    assert!(driver.admitted().await.is_empty());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_refused_tree_read_says_it_was_refused() {
    let driver = LinuxDriver::start(json!({"refuse_reads": true}), Some(AppAnswer::AllowOnce)).await;
    let bound = driver.bind(json!({"window_id": 2_097_155})).await.expect("bind_app");
    let (pid, _) = listed_window_executable(&bound);
    let error = driver.observe(pid).await.expect_err("refused read");
    // The driver's refusal, classified as on every other path (bounded_resource_outside_manifest).
    assert_ne!(error.code(), "downstream_failure", "{error:?}");
    assert_eq!(error.code(), "unsupported", "{error:?}");
    assert!(error.nothing_sent());
}



