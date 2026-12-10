//! The `screen::browser_helper` test that opens a whole `Host` (PART_HOT Wave 1c). The module moved to
//! goat2-host-screen; this test needs core, so it stays in the facade. The helpers below are copies of
//! that module's private node lookup and of its test helpers, unchanged.

use crate::HostMcp as _;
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

    // Verify HostOptions::browser_helper wires into Host::inner.screen.tab_port() & Host::screen_run.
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
    assert!(host.screen_state().tab_port().tabs_ready());
    assert_eq!(
        host.screen_state().tab_port().availability_json(),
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
        .mcp()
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

/// A host whose only tab route is the headless browser helper (no desktop relay), with a user
/// thread in an active run, as in the test above.
async fn helper_only_host(
    dir: &TempDir,
) -> (
    crate::core::Host,
    crate::api::Caller,
    Arc<BrowserHelperClient>,
) {
    use crate::api::Caller;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{EngineConfig, ModelSelection, RunId, RuntimeMode, ThreadKind};

    let _ = crate::screen::test_support::ensure_helper();
    let script = write_mock_script(dir, "gate_fallback.js", FULL_MOCK_SCRIPT);
    let fake_browser = dir.path().join("fake-chrome");
    fs::write(&fake_browser, "bin").unwrap();
    let client = Arc::new(BrowserHelperClient::new(make_config(
        script,
        Some(fake_browser),
    )));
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
    let card = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Skill gate test".into(),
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
    let run_id = RunId::new("run-gate-1");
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
    (host, caller, client)
}

/// A thread of `project_id` (or none) on `host`, as an agent caller.
fn device_caller(
    host: &crate::core::Host,
    project_id: Option<&str>,
    cwd: &str,
) -> crate::api::Caller {
    use goat2_contracts::{
        EngineConfig, ModelSelection, ProjectId, RunId, RuntimeMode, ThreadKind,
    };
    let card = crate::core::commands::create_thread(
        host,
        None,
        crate::core::commands::NewThread {
            project_id: project_id.map(ProjectId::new),
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Device caller".into(),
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
                cwd: cwd.to_owned(),
                interaction_mode: None,
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    crate::api::Caller {
        process_generation: 1,
        thread_id: card.id,
        run_id: RunId::new("run-device-caller"),
        kind: ThreadKind::User,
    }
}

/// Plan 2026-12-09 S13: a thread with no project follows the host's agent device access
/// setting (as `screen.phone()` already does) instead of a blanket `device_access_disabled`;
/// archived threads, unknown callers and threads whose project this machine does not have are
/// refused with their own reason, never the "turn the switch on" text.
#[tokio::test]
async fn device_access_follows_the_caller_outcome() {
    use crate::device::DeviceConfigureInput;
    let dir = TempDir::new().unwrap();
    let (host, projectless, _client) = helper_only_host(&dir).await;
    let cwd = dir.path().display().to_string();
    let authorize = |caller: crate::api::Caller| {
        let host = host.clone();
        async move {
            crate::mcp::device_dispatch::authorize_device_access(&host, &caller)
                .await
                .err()
                .map(|e| e.error().expect("refusal").reason.clone())
        }
    };
    let screenshot_reason = |caller: crate::api::Caller| {
        let host = host.clone();
        async move {
            let res = crate::mcp::device_dispatch::handle_host(
                &host,
                &caller,
                "device.screenshot",
                json!({}),
            )
            .await
            .expect("device path handled");
            res.error().map(|e| e.reason.clone())
        }
    };
    let set_agent_access = |on: bool| {
        let host = host.clone();
        async move {
            host.devices()
                .configure(DeviceConfigureInput {
                    agent_access_enabled: Some(on),
                    ..DeviceConfigureInput::default()
                })
                .await
                .expect("configure");
        }
    };

    // Host default on (fresh install): a project-less thread passes both access checks.
    assert_eq!(authorize(projectless.clone()).await, None);
    let reason = screenshot_reason(projectless.clone()).await;
    assert_ne!(
        reason.as_deref(),
        Some("device_access_disabled"),
        "{reason:?}"
    );

    // Host default off: the same thread is refused with the switch message.
    set_agent_access(false).await;
    assert_eq!(
        authorize(projectless.clone()).await.as_deref(),
        Some("device_access_disabled")
    );
    assert_eq!(
        screenshot_reason(projectless.clone()).await.as_deref(),
        Some("device_access_disabled")
    );
    set_agent_access(true).await;

    // A project this machine does not have: refused, with its own reason, even with access on.
    let missing = device_caller(&host, Some("prj-not-on-this-machine"), &cwd);
    assert_eq!(
        authorize(missing.clone()).await.as_deref(),
        Some("project_missing")
    );
    assert_eq!(
        screenshot_reason(missing).await.as_deref(),
        Some("project_missing")
    );

    // No card for the caller at all.
    let unknown = crate::api::Caller {
        thread_id: goat2_contracts::ThreadId::new("thr-not-here"),
        ..projectless.clone()
    };
    assert_eq!(
        authorize(unknown.clone()).await.as_deref(),
        Some("caller_unknown")
    );
    assert_eq!(
        screenshot_reason(unknown).await.as_deref(),
        Some("caller_unknown")
    );

    // Archived: refused with its own reason.
    host.append(
        &projectless.thread_id,
        vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
            goat2_contracts::ThreadChanged {
                archived_at: Some(Some(crate::util::now_rfc3339())),
                ..Default::default()
            },
        ))],
    )
    .unwrap();
    assert_eq!(
        authorize(projectless.clone()).await.as_deref(),
        Some("thread_archived")
    );
    assert_eq!(
        screenshot_reason(projectless).await.as_deref(),
        Some("thread_archived")
    );
    host.shutdown().await;
}

fn set_disabled_built_in(host: &crate::core::Host, disabled: &[&str]) {
    let disabled: Vec<String> = disabled.iter().map(|s| (*s).to_owned()).collect();
    host.settings_store()
        .update(move |s| s.disabled_built_in_skills = disabled.clone())
        .expect("settings update");
}

async fn run_cell(
    host: &crate::core::Host,
    caller: &crate::api::Caller,
    code: &str,
) -> serde_json::Value {
    use crate::api::{McpHost, SurfaceResult};
    let res = host
        .mcp()
        .screen_run(
            caller,
            serde_json::from_value(json!({ "code": code })).unwrap(),
            true,
        )
        .await;
    let SurfaceResult::Ok { value, .. } = res else {
        panic!("expected screen_run ok: {res:?}");
    };
    value
}

const OPEN_TAB_CELL: &str = r#"
    try {
        const tab = await screen.openTab({ url: "http://127.0.0.1:4123/" });
        return { opened: true };
    } catch (e) {
        return { code: e.code, nothingSent: e.nothingSent ?? null, nextStep: e.nextStep ?? null };
    }
"#;

const LIST_APPS_CELL: &str = r#"
    try { await screen.list_apps(); return { ok: true }; }
    catch (e) { return { code: e.code }; }
"#;

#[tokio::test]
async fn disabled_browser_skill_refuses_tab_calls_and_leaves_other_surfaces_alone() {
    let dir = TempDir::new().unwrap();
    let (host, caller, _client) = helper_only_host(&dir).await;

    // Enabled: the helper opens the tab.
    let value = run_cell(&host, &caller, OPEN_TAB_CELL).await;
    assert_eq!(value["value"]["opened"], true, "{value}");

    // Turned off between cells: the next tab call is refused before anything is sent.
    set_disabled_built_in(&host, &["browser"]);
    let value = run_cell(&host, &caller, OPEN_TAB_CELL).await;
    assert_eq!(value["value"]["code"], "skill_disabled", "{value}");
    assert_eq!(value["value"]["nothingSent"], true, "{value}");
    assert!(value["value"]["nextStep"].as_str().is_some(), "{value}");
    assert_eq!(value["availability"][0]["kind"], "tab");
    assert_eq!(value["availability"][0]["available"], false, "{value}");
    assert_eq!(
        value["availability"][0]["code"], "skill_disabled",
        "{value}"
    );

    // Browser off never blocks the app surface: its own (engine-missing) answer comes back.
    let value = run_cell(&host, &caller, LIST_APPS_CELL).await;
    assert_ne!(value["value"]["code"], "skill_disabled", "{value}");

    // Computer use off refuses app calls; the browser can come back on independently.
    set_disabled_built_in(&host, &["computer-use"]);
    let value = run_cell(&host, &caller, LIST_APPS_CELL).await;
    assert_eq!(value["value"]["code"], "skill_disabled", "{value}");
    let value = run_cell(&host, &caller, OPEN_TAB_CELL).await;
    assert_eq!(value["value"]["opened"], true, "{value}");
    host.shutdown().await;
}

#[tokio::test]
async fn live_capability_mask_counts_the_headless_helper_as_a_browser() {
    let dir = TempDir::new().unwrap();
    let (host, _caller, _client) = helper_only_host(&dir).await;
    assert!(!host.screen_state().screen_relay().is_attached());
    assert!(host.screen_state().tab_port().tabs_ready());
    let mut settings = host.settings_store().get();
    let mask = |settings: &goat2_contracts::HostSettings| {
        crate::core::actor::compute_live_capability_mask(
            &host, true, true, false, "codex", "codex", settings,
        )
    };
    assert!(mask(&settings).screen_capable);
    assert!(
        mask(&settings).browser_capable,
        "helper-ready tabs are a browser"
    );
    settings.disabled_built_in_skills = vec!["browser".into()];
    assert!(
        !mask(&settings).browser_capable,
        "the skill toggle still wins"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn agent_browser_access_off_clears_the_live_mask_and_tab_availability() {
    let dir = TempDir::new().unwrap();
    let (host, caller, _client) = helper_only_host(&dir).await;
    let browser_capable = |settings: &goat2_contracts::HostSettings| {
        crate::core::actor::compute_live_capability_mask(
            &host, true, true, false, "codex", "codex", settings,
        )
        .browser_capable
    };
    assert!(browser_capable(&host.settings_store().get()));
    host.settings_store()
        .update(|s| s.enable_agent_browser_access = false)
        .expect("settings update");
    assert!(
        !browser_capable(&host.settings_store().get()),
        "the live mask must agree with turn start and the tab gate"
    );
    let value = run_cell(&host, &caller, OPEN_TAB_CELL).await;
    assert_eq!(value["value"]["code"], "browser_disabled", "{value}");
    assert_eq!(value["availability"][0]["kind"], "tab", "{value}");
    assert_eq!(value["availability"][0]["available"], false, "{value}");
    assert_eq!(
        value["availability"][0]["code"], "browser_disabled",
        "{value}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn disabled_code_mode_skill_turns_code_run_off_live() {
    use crate::api::McpHost;
    let dir = TempDir::new().unwrap();
    let (host, caller, _client) = helper_only_host(&dir).await;
    let grant = crate::api::McpGrant {
        thread_id: caller.thread_id.clone(),
        process_generation: 1,
        host_generation: 1,
        model_id: None,
        screen_capable: true,
        driver_kind: Some("claudeAgent".into()),
        provider_instance_id: None,
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        agent_tool_listing: goat2_contracts::AgentToolListing::Core,
        client: None,
    };
    assert!(!host.mcp().is_code_mode_disabled_live(&grant));
    set_disabled_built_in(&host, &["code-mode"]);
    assert!(host.mcp().is_code_mode_disabled_live(&grant));
    set_disabled_built_in(&host, &[]);
    assert!(!host.mcp().is_code_mode_disabled_live(&grant));
    host.shutdown().await;
}

/// A process that starts while the code-mode skill is off never sees goat_run in tools/list, and
/// the decision stays frozen for that process; the next process follows the setting again.
#[tokio::test]
async fn disabled_code_mode_skill_keeps_goat_run_out_of_a_new_process_listing() {
    use crate::api::McpHost;
    let dir = TempDir::new().unwrap();
    let (host, caller, _client) = helper_only_host(&dir).await;
    // Windows keeps goat_run hidden until its sandbox probe is verified (win_sandbox.rs gate_reason); this test is
    // about the code-mode skill switch, so it starts from a verified probe there.
    #[cfg(windows)]
    host.sandbox_probe().record(
        "active",
        "current",
        crate::screen::win_sandbox::SandboxProbeOutcome::Ok,
    );
    let grant = |process_generation| crate::api::McpGrant {
        thread_id: caller.thread_id.clone(),
        process_generation,
        host_generation: 1,
        model_id: None,
        screen_capable: true,
        driver_kind: Some("claudeAgent".into()),
        provider_instance_id: None,
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        agent_tool_listing: goat2_contracts::AgentToolListing::Core,
        client: None,
    };
    assert!(
        host.mcp().resolve_code_mode_exposed(&grant(1)).await,
        "baseline"
    );
    set_disabled_built_in(&host, &["code-mode"]);
    assert!(!host.mcp().resolve_code_mode_exposed(&grant(2)).await);
    set_disabled_built_in(&host, &[]);
    assert!(
        !host.mcp().resolve_code_mode_exposed(&grant(2)).await,
        "frozen for the process"
    );
    assert!(host.mcp().resolve_code_mode_exposed(&grant(3)).await);
    host.shutdown().await;
}

#[tokio::test]
async fn disabled_phone_use_skill_refuses_agent_device_paths_and_reenables() {
    let dir = TempDir::new().unwrap();
    let (host, caller, _client) = helper_only_host(&dir).await;
    let reason = |res: crate::api::SurfaceResult| {
        res.error()
            .unwrap_or_else(|| panic!("expected a refusal, got {res:?}"))
            .reason
            .clone()
    };

    set_disabled_built_in(&host, &["phone-use"]);
    for path in ["device.list", "device.open", "device.screenshot"] {
        let res = crate::mcp::device_dispatch::handle_host(&host, &caller, path, json!({}))
            .await
            .expect("device path handled");
        assert_eq!(reason(res), "skill_disabled", "{path}");
    }
    let pre = crate::mcp::device_dispatch::authorize_device_access(&host, &caller)
        .await
        .expect_err("device open pre-check refuses");
    assert_eq!(reason(pre), "skill_disabled");

    // Back on: the phone-use gate no longer answers (this project-less thread then follows the
    // host's agent device access setting, on by default, so neither refusal answers).
    set_disabled_built_in(&host, &[]);
    let res =
        crate::mcp::device_dispatch::handle_host(&host, &caller, "device.screenshot", json!({}))
            .await
            .expect("device path handled");
    let after = res.error().map(|e| e.reason.clone());
    assert!(
        !matches!(
            after.as_deref(),
            Some("skill_disabled" | "device_access_disabled")
        ),
        "{after:?}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn disabled_screen_code_skill_refuses_screen_run() {
    use crate::api::McpHost;
    let dir = TempDir::new().unwrap();
    let (host, caller, _client) = helper_only_host(&dir).await;
    set_disabled_built_in(&host, &["screen-code"]);
    let res = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(json!({"code": "return 7"})).unwrap(),
            true,
        )
        .await;
    assert_eq!(
        res.error()
            .unwrap_or_else(|| panic!("expected skill_disabled, got {res:?}"))
            .reason,
        "skill_disabled"
    );
    set_disabled_built_in(&host, &[]);
    let value = run_cell(&host, &caller, "return 7").await;
    assert_eq!(value["value"], 7, "{value}");
    host.shutdown().await;
}

/// Phone Use stands on its own: with no desktop app engine (no Computer Use driver or helper),
/// `computerUseEnabled` off and the computer-use skill off, the phone-use skill stays on for the
/// thread, device paths are not refused, and a `screen.phone()` call is never answered with a
/// Computer Use refusal or told to turn Computer Use on.
#[tokio::test]
async fn phone_use_works_with_computer_use_off_and_no_desktop_driver() {
    let dir = TempDir::new().unwrap();
    let (host, caller, _client) = helper_only_host(&dir).await;
    assert!(host.options().app_engine.is_none(), "no desktop CUA driver");
    host.settings_store()
        .update(|s| {
            s.computer_use_enabled = false;
            s.disabled_built_in_skills = vec!["computer-use".into()];
        })
        .expect("settings update");
    let settings = host.settings_store().get();
    let mask = crate::core::actor::compute_live_capability_mask(
        &host, true, true, true, "codex", "codex", &settings,
    );
    assert!(!mask.computer_use_enabled);
    assert!(
        mask.phone_use_enabled,
        "phone use does not need computer use"
    );

    let res = crate::mcp::device_dispatch::handle_host(&host, &caller, "device.list", json!({}))
        .await
        .expect("device path handled");
    if let Some(err) = res.error() {
        assert!(!err.reason.contains("computer_use"), "{err:?}");
        assert_ne!(err.reason, "skill_disabled", "{err:?}");
    }

    let value = run_cell(
        &host,
        &caller,
        r#"try { const phone = await screen.phone(); return await phone.describe(); }
           catch (e) { return { code: e.code, message: e.message ?? null, nextStep: e.nextStep ?? null }; }"#,
    )
    .await;
    let text = value["value"].to_string().to_ascii_lowercase();
    assert!(!text.contains("computer use"), "{value}");
    assert!(!text.contains("computer_use"), "{value}");
    assert_ne!(value["value"]["code"], "skill_disabled", "{value}");
    host.shutdown().await;
}
