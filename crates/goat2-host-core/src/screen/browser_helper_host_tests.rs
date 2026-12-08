//! The `screen::browser_helper` test that opens a whole `Host` (PART_HOT Wave 1c). The module moved to
//! goat2-host-screen; this test needs core, so it stays in the facade. The helpers below are copies of
//! that module's private node lookup and of its test helpers, unchanged.

use crate::screen::browser_helper::{BrowserHelperClient, BrowserHelperConfig, FallbackTabPort};
use crate::screen::relay::{TabPort, TabRelay, new_credential};
use serde_json::json;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

fn resolve_node_in_path(path_var: Option<&OsStr>) -> Option<PathBuf> {
    // On Windows only node.exe: a node.cmd shim would run through cmd.exe.
    resolve_in_path(
        OsStr::new(if cfg!(windows) { "node.exe" } else { "node" }),
        path_var,
    )
}

fn resolve_in_path(program: &OsStr, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    for dir in std::env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn node_binary() -> PathBuf {
    resolve_node_in_path(std::env::var_os("PATH").as_deref())
        .expect("node must be available on PATH for browser_helper tests")
}

fn write_mock_script(dir: &TempDir, name: &str, source: &str) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, source).expect("write mock helper script");
    path
}

fn make_config(script: PathBuf, executable_path: Option<PathBuf>) -> BrowserHelperConfig {
    BrowserHelperConfig {
        program: node_binary(),
        args: vec![script.into_os_string()],
        run_as_node: false,
        executable_path,
        chrome_headless_shell_dir: None,
        max_tabs_per_thread: Some(8),
        max_tabs_total: Some(16),
        idle_timeout_ms: Some(60_000),
        init_timeout: Duration::from_secs(10),
    }
}

fn make_relay(serves: bool) -> Arc<TabRelay> {
    let relay = TabRelay::with_credential(new_credential());
    let relay = if serves { relay } else { relay.disabled() };
    relay.set_environment("env".to_owned());
    Arc::new(relay)
}

const FULL_MOCK_SCRIPT: &str = r#"
const fs = require("fs");
const readline = require("readline");

const markerPath = process.argv[2] || "";
if (markerPath) {
  fs.writeFileSync(markerPath, "spawned");
}

const EPOCH = "0123456789abcdef0123456789abcdef";
let nextTab = 1;

function send(msg) {
  process.stdout.write(JSON.stringify(msg) + "\n");
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({
      id: req.id,
      result: {
        protocol: 1,
        epoch: EPOCH,
        browserAvailable: true,
        receivedMaxTabs: req.params.maxTabsPerThread ?? null,
      },
    });
    return;
  }
  if (req.method === "probe") {
    send({ id: req.id, result: { browserAvailable: true } });
    return;
  }
  if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    rl.close();
    process.exit(0);
    return;
  }
  if (req.method === "tab_request") {
    const p = req.params;
    const op = p.request.op;
    if (op === "open") {
      const id = "tab-" + nextTab++;
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            tabRef: { threadId: p.threadKey, tabId: id, generation: 1 },
            value: {
              url: p.request.url,
              budgetMs: p.budgetMs,
              deadlineAtMs: p.deadlineAtMs,
              requestId: p.requestId,
            },
            truncated: false,
            receipt: { kind: "dispatched", requestId: p.requestId },
          },
        },
      });
      return;
    }
    if (op === "observe") {
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            value: {
              url: "http://127.0.0.1:4123/",
              title: "Example Page",
              surfaceGeneration: 1,
              elements: [{ frameId: "main", backendNodeId: 101, role: "button", name: "Go", bounds: { x: 10, y: 20, width: 80, height: 30 } }],
            },
            truncated: false,
          },
        },
      });
      return;
    }
    if (op === "click") {
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            value: { clicked: true },
            truncated: false,
            receipt: { kind: "dispatched", requestId: p.requestId },
          },
        },
      });
      return;
    }
    if (op === "close") {
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            truncated: false,
            receipt: { kind: "dispatched", requestId: p.requestId },
          },
        },
      });
      return;
    }
    send({
      id: req.id,
      result: {
        outcome: { kind: "refused", reason: "unsupported_op" },
      },
    });
  }
});
"#;

#[tokio::test]
async fn headless_host_screen_run_routes_tabs_through_fallback_helper() {
    use crate::api::{Caller, McpHost, SurfaceResult};
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::screen::child::CellRequest;
    use crate::screen::supervisor::Supervisor;
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{EngineConfig, ModelSelection, RunId, RuntimeMode, ThreadKind};

    let helper_bin = crate::screen::test_support::ensure_helper();
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "host_fallback.js", FULL_MOCK_SCRIPT);
    let fake_browser = dir.path().join("fake-chrome");
    fs::write(&fake_browser, "bin").unwrap();
    let client = Arc::new(BrowserHelperClient::new(make_config(
        script,
        Some(fake_browser),
    )));

    // Exercise real goat2-screen-cell -> Supervisor -> FallbackTabPort -> BrowserHelperClient
    // with NO desktop attached and desktop relay disabled (simulating Linux headless host).
    let relay = make_relay(false);
    assert!(!relay.serves());
    assert!(!relay.is_attached());
    let port = Arc::new(FallbackTabPort::new(relay, Some(client.clone())));
    assert!(port.tabs_ready());
    assert_eq!(
        port.availability_json(),
        json!({"kind": "tab", "available": true})
    );

    let supervisor = Supervisor::with_app_engine(helper_bin, None)
        .with_tab_port(Some(port.clone() as Arc<dyn TabPort>))
        .with_browser_policy(Arc::new(
            crate::screen::browser_policy::AllowAllBrowserPolicy,
        ));
    let req = CellRequest {
        brain_deadline: None,
        run_id: "r1",
        turn_id: "turn1",
        cell_id: "cell1",
        code: r#"
            const tab = await screen.openTab({ url: "http://127.0.0.1:4123/" });
            const obs = await tab.observe();
            await tab.click(obs.ref(1));
            await tab.close();
            return { title: obs.title, url: obs.url, text: obs.indexedText };
        "#,
        reset: true,
        limits: json!({}),
        wall_ms: 30_000,
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        mode: crate::screen::goat_port::CellMode::Screen,
        code_ctx: None,
    };
    let out = supervisor
        .run(supervisor.admit("headless-t1").unwrap(), req)
        .await
        .expect("cell ran");
    assert_eq!(
        out.frame["status"], "completed",
        "headless screen cell must complete: {}",
        out.frame
    );
    assert_eq!(out.frame["value"]["title"], "Example Page");
    assert!(
        out.frame["value"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("Go")),
        "expected button text in indexedText: {}",
        out.frame
    );

    // Verify HostOptions::browser_helper wires into Host::inner.tab_port & Host::screen_run.
    let host_dir = dir.path().join("host-data");
    fs::create_dir_all(&host_dir).unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(&host_dir).unwrap().0);
    let mut opts = HostOptions::new(
        host_dir.clone(),
        1,
        "tok".into(),
        dir.path().display().to_string(),
    );
    opts.browser_helper = Some(client.clone());
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(&host_dir).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();
    assert!(host.inner.tab_port.tabs_ready());
    assert_eq!(
        host.inner.tab_port.availability_json(),
        json!({"kind": "tab", "available": true})
    );
    let card = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Headless fallback test".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
                interaction_mode: None,
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    let run_id = RunId::new("run-headless-1");
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        process_generation: 1,
        thread_id: card.id.clone(),
        run_id,
        kind: ThreadKind::User,
    };
    let res = host
        .screen_run(
            &caller,
            serde_json::from_value(json!({"code": "return 7"})).unwrap(),
            true,
        )
        .await;
    let SurfaceResult::Ok { value, .. } = res else {
        panic!("expected screen_run ok: {res:?}");
    };
    assert_eq!(
        value["availability"],
        json!([{"kind": "tab", "available": true}])
    );
    host.shutdown().await;
}
