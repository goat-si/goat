//! Local servers of projects through the real MCP pipeline and the person's commands: what a server outlives, and what an
//! agent cannot do. The programs run for real under a stand-in for herdr-core. This test program is the server.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    CommandError, CommandValue, ProjectId, ProjectServer, RuntimeMode, ThreadId,
};
use goat2_host::api::{McpGrant, McpHost as _, SurfaceResult, WsHost as _};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::mcp::Service;
use goat2_host::mcp::circuit_breaker::{CircuitBreakerConfig, McpCircuitBreaker};
use goat2_host::stall::StallRecorder;
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_mcp_dispatch::mcp::extra_dispatch::test_support::{
    reopen_store, sample_probe, start_thread_in_project,
};
use goat2_host_terminal::TerminalConfig;
use goat2_host_terminal::fake_core::FakeCore;
use goat2_host_testkit as _;
use serde_json::{Value, json};

const SERVE: &str = "PROJECT_SERVERS_TEST_SERVE";
const WAIT: Duration = Duration::from_secs(20);

/// The server of these tests. Without the variable this is an empty test.
#[test]
fn server_program() {
    if std::env::var_os(SERVE).is_none() {
        return;
    }
    let listener =
        TcpListener::bind(("127.0.0.1", std::env::var("PORT").unwrap().parse().unwrap())).unwrap();
    println!("ready");
    for stream in listener.incoming() {
        drop(stream);
    }
}

fn command(word: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    format!(
        "{SERVE}=1 exec '{}' --exact server_program --nocapture # {word}",
        exe.display()
    )
}

struct Rig {
    core: FakeCore,
    data: tempfile::TempDir,
    work: tempfile::TempDir,
    codex: FakeEngine,
    /// None between two hosts.
    running: Option<Host>,
}

async fn open_host(core: &FakeCore, data: &Path, codex: &FakeEngine) -> Host {
    let mut opts = HostOptions::new(
        data.to_path_buf(),
        1,
        "ui-token".into(),
        data.display().to_string(),
    );
    opts.memory_sample = Duration::from_secs(3600);
    opts.grant_wait = Duration::ZERO;
    opts.archive_teardown_grace = Duration::ZERO;
    opts.plan_mode_enabled = true;
    opts.terminal_config = Some(TerminalConfig {
        data_dir: data.to_path_buf(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 100,
        history_bytes: 1 << 16,
    });
    let factories: BTreeMap<String, Arc<dyn goat2_host::engine::EngineFactory>> =
        [("codex".to_owned(), Arc::new(codex.clone()) as Arc<_>)].into();
    let store = reopen_store(data).await;
    let host = Host::open_with_factories(
        opts,
        Arc::new(store),
        factories,
        StallRecorder::open(data).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

impl Rig {
    fn host(&self) -> &Host {
        self.running.as_ref().unwrap()
    }

    async fn new() -> Self {
        let core = FakeCore::start(Vec::new()).await;
        core.run_programs();
        let (data, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let codex = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        codex.set_probe(Ok(sample_probe()));
        let host = open_host(&core, data.path(), &codex).await;
        let rig = Self {
            core,
            data,
            work,
            codex,
            running: Some(host),
        };
        rig.ok(json!({"type": "refresh_providers", "refreshModels": true}))
            .await;
        rig
    }

    async fn send(&self, mut frame: Value) -> Result<CommandValue, CommandError> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let id = format!(
            "c-{}",
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        frame["reqId"] = json!(id);
        if frame.get("clientRequestId").is_none() {
            frame["clientRequestId"] = json!(id);
        }
        self.host()
            .command(serde_json::from_value(frame).unwrap())
            .await
    }

    async fn ok(&self, frame: Value) -> CommandValue {
        let sent = frame.to_string();
        self.send(frame)
            .await
            .unwrap_or_else(|error| panic!("{sent}: {error:?}"))
    }

    async fn servers(&self, frame: Value) -> Vec<ProjectServer> {
        self.ok(frame).await.project_servers.unwrap().servers
    }

    async fn project(&self, name: &str) -> ProjectId {
        let root = self.work.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let created = self
            .ok(json!({"type": "create_project", "title": name, "workspaceRoot": root}))
            .await;
        created.project_created.unwrap().project.id
    }

    async fn agent(&self, key: &str, name: &str, project: &ProjectId, mode: RuntimeMode) -> Agent {
        let cwd = self.work.path().join(name).display().to_string();
        let project = Some(project.clone());
        let (thread, _) = start_thread_in_project(
            self.host(),
            &self.codex,
            key,
            &cwd,
            mode,
            None,
            None,
            project,
        )
        .await;
        let token = (self.codex.calls().into_iter().rev())
            .find_map(|call| match call {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == thread => Some(mcp_token),
                _ => None,
            })
            .unwrap();
        Agent {
            thread,
            grant: self.host().mcp().grant(&token).unwrap(),
            service: Service::for_test(Arc::new(goat2_host_mcp_dispatch::McpSurface(
                self.host().clone(),
            ))),
            breaker: McpCircuitBreaker::new(CircuitBreakerConfig::default()).unwrap(),
        }
    }

    fn pids(&self) -> Vec<Value> {
        let live = |record: &Value| record["state"] == "live";
        self.core
            .records()
            .into_iter()
            .filter(live)
            .map(|record| record["pid"].clone())
            .collect()
    }
}

/// Nothing of a failed test may go on running.
impl Drop for Rig {
    fn drop(&mut self) {
        for pid in self.pids().iter().filter_map(Value::as_i64) {
            let _ = std::process::Command::new("kill")
                .args(["-9", "--", &format!("-{pid}")])
                .status();
        }
    }
}

struct Agent {
    thread: ThreadId,
    grant: McpGrant,
    service: Service,
    breaker: McpCircuitBreaker,
}

impl Agent {
    async fn call(&self, path: &str, args: Value) -> SurfaceResult {
        self.service
            .call(&self.breaker, self.grant.clone(), path, args)
            .await
    }

    async fn ok(&self, path: &str, args: Value) -> Value {
        match self.call(path, args.clone()).await {
            SurfaceResult::Ok { value, .. } => value,
            other => panic!("{path} {args}: {other:?}"),
        }
    }

    async fn reason(&self, path: &str, args: Value) -> String {
        match self.call(path, args.clone()).await {
            SurfaceResult::Error { error } => error.reason.to_string(),
            other => panic!("{path} {args}: {other:?}"),
        }
    }

    async fn start(&self, word: &str) -> Value {
        let args = json!({"command": command(word), "name": word, "clientRequestId": format!("start-{word}")});
        let started = self.ok("server.start", args).await;
        assert_eq!(started["server"]["status"], "running", "{started}");
        started["server"].clone()
    }
}

fn answers(server: &Value) -> bool {
    let port = u16::try_from(server["port"].as_u64().unwrap()).unwrap();
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

async fn until(what: &str, mut check: impl AsyncFnMut() -> bool) {
    let wait = async {
        while !check().await {
            // discipline-allow: test-fixed-sleep bounded poll of a real host and real processes
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(WAIT, wait)
        .await
        .unwrap_or_else(|_| panic!("never: {what}"));
}

/// V1, V2 and V3 for one server: the end of the turn, the archive and the deletion of its thread, and a new host.
#[tokio::test]
async fn a_server_outlives_its_turn_its_thread_and_the_host() {
    let mut rig = Rig::new().await;
    let project = rig.project("app").await;
    let agent = rig
        .agent("starter", "app", &project, RuntimeMode::FullAccess)
        .await;
    let server = agent.start("web").await;
    let pids = rig.pids();
    let list = json!({"type": "project_server_list", "projectId": project});
    // A terminal of the thread shows that each step does end what belongs to a thread.
    let own = async |rig: &Rig, thread: &ThreadId| {
        let terminals = rig.host().terminals().unwrap();
        terminals
            .open(
                thread.as_str(),
                "/tmp",
                vec!["/bin/sleep".into(), "600".into()],
                80,
                24,
            )
            .await
            .unwrap()
            .address
    };
    let is_gone = async |rig: &Rig, address: &str| {
        until("the thread's own terminal ends", async || {
            !rig.core
                .records()
                .iter()
                .any(|record| record["address"] == address)
        })
        .await;
    };
    let survives = async |rig: &Rig, step: &str| {
        assert!(answers(&server), "after {step}");
        let now = rig.servers(list.clone()).await;
        assert_eq!(
            serde_json::to_value(&now[0].server).unwrap(),
            {
                let of = |key: &str| server[key].clone();
                json!({"serverId": of("serverId"), "projectId": of("projectId"), "name": "web", "url": of("url"), "status": "running"})
            },
            "after {step}"
        );
        assert_eq!(rig.pids(), pids, "after {step}");
    };

    assert!(rig.codex.finish_turn(&agent.thread, "done"));
    until("the turn ends", async || {
        rig.host()
            .runtime_of(&agent.thread)
            .is_none_or(|runtime| runtime.active_run.is_none())
    })
    .await;
    survives(&rig, "the end of the turn").await;

    let address = own(&rig, &agent.thread).await;
    rig.ok(json!({"type": "archive_thread", "threadId": agent.thread, "archived": true}))
        .await;
    is_gone(&rig, &address).await;
    survives(&rig, "the archive of the thread").await;

    rig.ok(json!({"type": "archive_thread", "threadId": agent.thread, "archived": false}))
        .await;
    let address = own(&rig, &agent.thread).await;
    rig.ok(json!({"type": "delete_thread", "threadId": agent.thread}))
        .await;
    is_gone(&rig, &address).await;
    survives(&rig, "the deletion of the thread").await;
    let receipts = rig
        .ok(json!({"type": "list_delete_receipts"}))
        .await
        .delete_receipts
        .unwrap_or_default();
    for receipt in *receipts {
        rig.ok(json!({"type": "purge_delete_receipt", "receiptId": receipt.receipt_id}))
            .await;
    }
    survives(&rig, "the final deletion of the thread").await;

    // The first host lets go of its store before the second opens it.
    rig.host().shutdown().await;
    drop(agent);
    drop(rig.running.take());
    assert!(
        answers(&server) && rig.pids() == pids,
        "the host's end is not the server's"
    );
    let orphan =
        json!({"goat2.data": rig.data.path().display().to_string(), "goat2.thread": "thr_gone"});
    rig.core.add_record("t900", orphan);
    rig.running = Some(open_host(&rig.core, rig.data.path(), &rig.codex).await);
    is_gone(&rig, "t900").await;
    survives(&rig, "the start of a new host and its sweep").await;
    let id = server["serverId"].clone();
    let logs = rig
        .ok(json!({"type": "project_server_logs", "serverId": id}))
        .await;
    assert!(
        logs.project_servers
            .unwrap()
            .logs
            .unwrap()
            .contains("ready")
    );

    // The deletion of the project does end it.
    rig.ok(json!({"type": "delete_project", "projectId": project, "force": true}))
        .await;
    until("the server ends with its project", async || {
        !answers(&server)
    })
    .await;
    until("and leaves the list", async || {
        rig.servers(json!({"type": "project_server_list"}))
            .await
            .is_empty()
    })
    .await;
    assert_eq!(rig.pids(), [] as [Value; 0]);
    rig.host().shutdown().await;
}

/// V8
#[tokio::test]
async fn an_agent_cannot_keep_a_server_or_reach_another_project() {
    let rig = Rig::new().await;
    let (mine, other) = (rig.project("mine").await, rig.project("other").await);
    let agent = rig.agent("a", "mine", &mine, RuntimeMode::FullAccess).await;
    let stranger = rig
        .agent("b", "other", &other, RuntimeMode::FullAccess)
        .await;
    let kept = agent.start("kept").await;
    let plain = agent.start("plain").await;
    let foreign = stranger.start("foreign").await;
    let kept_id = kept["serverId"].clone();

    // No tool takes keepRunning, in any spelling, and nothing changes when one is asked.
    for path in [
        "start", "list", "open", "logs", "restart", "stop", "stop_all",
    ]
    .map(|name| format!("server.{name}"))
    {
        for key in ["keepRunning", "keep_running"] {
            let mut args =
                json!({"serverId": kept_id, "command": command("x"), "clientRequestId": "k"});
            match path.as_str() {
                "server.start" => drop(args.as_object_mut().unwrap().remove("serverId")),
                "server.list" => args = json!({}),
                "server.open" | "server.logs" => args = json!({"serverId": kept_id}),
                "server.stop_all" => args = json!({"clientRequestId": "k"}),
                _ => drop(args.as_object_mut().unwrap().remove("command")),
            }
            args[key] = json!(true);
            assert_eq!(
                agent.reason(&path, args).await,
                "invalid_params",
                "{path} {key}"
            );
        }
    }
    let all = rig.servers(json!({"type": "project_server_list"})).await;
    assert!(all.len() == 3 && all.iter().all(|server| !server.keep_running));

    // The limits of a person are not an agent's to change.
    for key in [
        "projectServerIdleMinutes",
        "projectServerMaxPerProject",
        "projectServerMaxGlobal",
        "projectServerMemoryCapMiB",
    ] {
        let patch = json!({"patch": {key: 1}, "clientRequestId": format!("s-{key}")});
        let refused = agent.call("environment.settings_update", patch).await;
        assert!(
            !matches!(refused, SurfaceResult::Ok { .. }),
            "{key}: {refused:?}"
        );
    }
    let settings = rig.host().settings_store().get();
    assert_eq!(settings.project_server_max_per_project, 3);

    // Another project's server does not exist for this agent.
    let foreign_id = foreign["serverId"].clone();
    for path in ["server.open", "server.logs"] {
        assert_eq!(
            agent.reason(path, json!({"serverId": foreign_id})).await,
            "not_found"
        );
    }
    for path in ["server.restart", "server.stop"] {
        let args = json!({"serverId": foreign_id, "clientRequestId": path});
        assert_eq!(agent.reason(path, args).await, "not_found");
    }
    let list = agent.ok("server.list", json!({})).await;
    assert_eq!(list["servers"].as_array().unwrap().len(), 2);

    // A person keeps one. The agent's stop of all leaves it alone, and the person's does not.
    let keep = json!({"type": "project_server_set_keep_running", "serverId": kept_id, "keepRunning": true});
    assert!(rig.servers(keep).await[0].keep_running);
    let stopped = agent
        .ok("server.stop_all", json!({"clientRequestId": "all"}))
        .await;
    assert_eq!(stopped["skippedKeepRunningIds"], json!([kept_id]));
    assert_eq!(stopped["stopped"][0]["serverId"], plain["serverId"]);
    assert!(answers(&kept) && answers(&foreign) && !answers(&plain));
    let stop_all = json!({"type": "project_server_stop_all", "projectId": mine, "clientRequestId": "person-all"});
    assert_eq!(rig.servers(stop_all.clone()).await.len(), 1);
    assert!(!answers(&kept) && answers(&foreign));
    // The same command again answers the same and does nothing.
    let again = rig.ok(stop_all).await;
    assert_eq!(
        (again.deduped, again.project_servers.unwrap().servers.len()),
        (Some(true), 1)
    );
    rig.ok(json!({"type": "project_server_stop_all"})).await;
    assert_eq!(rig.pids(), [] as [Value; 0]);
    rig.host().shutdown().await;
}

#[tokio::test]
async fn writes_ask_a_person_in_approval_mode_and_reads_do_not() {
    let rig = Rig::new().await;
    let project = rig.project("app").await;
    let agent = rig
        .agent("a", "app", &project, RuntimeMode::ApprovalRequired)
        .await;
    assert_eq!(
        agent.ok("server.list", json!({})).await,
        json!({"servers": []})
    );
    // What can never run is refused without bothering anybody.
    let external = json!({"command": "vite --host 0.0.0.0", "clientRequestId": "x"});
    assert_eq!(
        agent.reason("server.start", external).await,
        "loopback_only_policy"
    );

    let args = json!({"command": command("web"), "clientRequestId": "s"});
    let SurfaceResult::NeedsHuman { handoff, .. } = agent.call("server.start", args.clone()).await
    else {
        panic!("a person decides");
    };
    assert!(rig.pids().is_empty());
    rig.ok(json!({"type": "resolve_request", "threadId": agent.thread, "requestId": handoff.handoff_id, "outcome": "accept"})).await;
    let mut server = Value::Null;
    until("the approved start runs", async || {
        match agent.call("server.start", args.clone()).await {
            SurfaceResult::Ok { value, .. } => {
                server = value["server"].clone();
                true
            }
            _ => false,
        }
    })
    .await;
    assert!(answers(&server));
    let stop = json!({"serverId": server["serverId"], "clientRequestId": "stop"});
    for (path, args) in [
        ("server.stop", stop.clone()),
        ("server.restart", stop),
        ("server.stop_all", json!({"clientRequestId": "all"})),
    ] {
        let asked = agent.call(path, args).await;
        assert!(
            matches!(asked, SurfaceResult::NeedsHuman { .. }),
            "{path}: {asked:?}"
        );
    }
    assert!(answers(&server));
    rig.ok(json!({"type": "project_server_stop_all"})).await;
    rig.host().shutdown().await;
}

#[tokio::test]
async fn a_person_restarts_stops_and_removes_a_server() {
    let rig = Rig::new().await;
    let project = rig.project("app").await;
    let agent = rig
        .agent("a", "app", &project, RuntimeMode::FullAccess)
        .await;
    let server = agent.start("web").await;
    let id = &server["serverId"];
    let act =
        |action: &str| json!({"type": "project_server_action", "serverId": id, "action": action});
    let before = rig.pids();
    let restarted = rig.servers(act("restart")).await;
    assert_eq!(restarted[0].server.url, server["url"].as_str().unwrap());
    assert_ne!(rig.pids(), before);
    assert!(answers(&server));
    assert_eq!(
        rig.servers(act("open")).await[0].server,
        restarted[0].server
    );
    assert_eq!(
        serde_json::to_value(rig.servers(act("stop")).await[0].server.status).unwrap(),
        "stopped"
    );
    assert_eq!(
        rig.send(act("open")).await.unwrap_err().reason,
        "not_running"
    );
    assert!(rig.servers(act("remove")).await.is_empty());
    assert_eq!(rig.send(act("stop")).await.unwrap_err().reason, "not_found");
    rig.host().shutdown().await;
}
