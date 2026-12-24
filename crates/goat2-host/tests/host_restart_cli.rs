//! `goat2 host restart` against real hosts (#7237): it refuses while work runs, proves the host before it stops it,
//! and ends only once another start of the host answers.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::config::{EngineChoice, HostConfig, HostOwner};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::server::{HostJson, read_host_json, request_stop, status, write_host_json};
use goat2_host_testkit::private_tempdir;
use serde_json::Value;

/// The binary with a scratch home: no service of this machine and no host identity reaches it.
fn command(program: &str, home: &Path) -> Command {
    let mut cmd = Command::new(program);
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.env("GOAT2_ENGINE", "fake")
        .env("GOAT2_SHELL_PROBE", "0")
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .stdin(Stdio::null());
    cmd
}

/// Runs `goat2 --json --data-dir <dir> host restart <args>`: its exit code and its answer.
fn restart(dir: &Path, home: &Path, args: &[&str]) -> (i32, Value) {
    let output = command(env!("CARGO_BIN_EXE_goat2"), home)
        .args(["--json", "--data-dir"])
        .arg(dir)
        .args(["host", "restart"])
        .args(args)
        .output()
        .expect("goat2 runs");
    let text = [output.stdout, output.stderr].concat();
    let text = String::from_utf8_lossy(&text);
    let answer = serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("{e}: {text}"));
    (output.status.code().unwrap_or(-1), answer)
}

fn record(dir: &Path) -> HostJson {
    read_host_json(&dir.join("host.json")).expect("host.json")
}

/// A real `goat2-host serve`, reaped when it ends as its real parent would. Whatever serves the folder at the end
/// of the test is stopped.
struct Served<'a>(&'a Path);

impl<'a> Served<'a> {
    fn start(dir: &'a Path, home: &Path) -> Self {
        let mut child: Child = command(env!("CARGO_BIN_EXE_goat2-host"), home)
            .args(["serve", "--port", "0", "--data-dir"])
            .arg(dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::spawn(move || child.wait());
        let served = Self(dir);
        let deadline = Instant::now() + Duration::from_secs(60);
        while status(dir)["running"] != true {
            // discipline-allow: test-wall-clock the bound of a poll on a real host
            assert!(Instant::now() < deadline, "the server never answered");
            // discipline-allow: test-fixed-sleep bounded poll, never a fixed wait
            std::thread::sleep(Duration::from_millis(100));
        }
        served
    }
}

impl Drop for Served<'_> {
    fn drop(&mut self) {
        let _ = request_stop(self.0);
    }
}

fn cfg(dir: &Path, owner: HostOwner) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: None,
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner_id: (owner == HostOwner::App).then(|| "install-a".to_owned()),
        owner,
    }
}

fn holding_engine() -> FakeEngine {
    FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
}

async fn start_work(host: &goat2_host::core::Host, fake: &FakeEngine) -> ThreadId {
    let thread = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            kind: ThreadKind::User,
            title: Some("busy".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("go".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while fake.active_turn(&thread).is_none() {
        // discipline-allow: test-wall-clock the bound of a poll on a real host
        assert!(Instant::now() < deadline, "the engine never ran");
        // discipline-allow: test-fixed-sleep bounded poll, never a fixed wait
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    thread
}

async fn restart_async(dir: &Path, home: &Path, args: &'static [&'static str]) -> (i32, Value) {
    let (dir, home) = (dir.to_owned(), home.to_owned());
    tokio::task::spawn_blocking(move || restart(&dir, &home, args))
        .await
        .unwrap()
}

#[test]
fn an_idle_host_without_a_manager_is_stopped_and_started_again() {
    let (dir, home) = (private_tempdir(), private_tempdir());
    let _served = Served::start(dir.path(), home.path());
    let old = record(dir.path());

    let (code, answer) = restart(dir.path(), home.path(), &[]);

    assert_eq!(code, 0, "{answer}");
    assert_eq!(answer["restarted"], true, "{answer}");
    assert_eq!(answer["startedBy"], "goat2", "{answer}");
    assert_eq!(answer["startup"], "operational", "{answer}");
    assert_eq!(answer["previous"]["pid"], old.pid, "{answer}");
    let new = record(dir.path());
    assert_eq!(answer["pid"], new.pid, "{answer}");
    assert_ne!(new.instance, old.instance);
    assert_eq!(new.port, old.port, "clients find it at the same port");
    assert_eq!(status(dir.path())["running"], true);
    assert_eq!(
        goat2_host_service::host_process::process_gone(old.pid),
        Some(true),
        "the old process has exited"
    );
    let token = old.token.unwrap();
    assert!(!answer.to_string().contains(&token), "the token leaked");
}

/// The SSH session that ran the command drops between the stop and the start: the machine still gets its host back.
#[test]
fn a_closed_terminal_does_not_leave_the_machine_without_a_host() {
    let (dir, home) = (private_tempdir(), private_tempdir());
    let _served = Served::start(dir.path(), home.path());
    let old = record(dir.path());
    let mut cli = command(env!("CARGO_BIN_EXE_goat2"), home.path())
        .args(["--json", "--data-dir"])
        .arg(dir.path())
        .args(["host", "restart"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    // A clean stop removes host.json, so from here the command alone brings the next host up.
    let deadline = Instant::now() + Duration::from_secs(60);
    while dir.path().join("host.json").exists() {
        // discipline-allow: test-wall-clock the bound of a poll on a real host
        assert!(Instant::now() < deadline, "the old host never stopped");
        // discipline-allow: test-fixed-sleep bounded poll, never a fixed wait
        std::thread::sleep(Duration::from_millis(5));
    }
    let pid = i32::try_from(cli.id()).unwrap();
    // SAFETY: signals this test's own child, which is not reaped yet.
    unsafe { libc::kill(pid, libc::SIGHUP) };
    assert!(cli.wait().unwrap().success());
    assert_eq!(status(dir.path())["running"], true);
    assert_ne!(record(dir.path()).instance, old.instance);
}

/// The app's host: the host itself refuses while a thread works, --force stops it, and the app (played by this test, as
/// apps/desktop/src/hostSupervisor.ts does) starts the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_holds_a_restart_back_until_it_is_forced() {
    let (dir, home) = (private_tempdir(), private_tempdir());
    let fake = holding_engine();
    let running = goat2_host::server::start_with_engine(
        cfg(dir.path(), HostOwner::App),
        Some(Arc::new(fake.clone())),
    )
    .await
    .unwrap();
    start_work(&running.host, &fake).await;
    let first = running.instance.clone();

    let (code, answer) = restart_async(dir.path(), home.path(), &[]).await;
    assert_eq!(
        (code, answer["code"].as_str()),
        (1, Some("host_busy")),
        "{answer}"
    );
    assert!(
        answer["message"].as_str().unwrap().contains("1 thread"),
        "{answer}"
    );
    assert!(
        !running.lifecycle.stopping(),
        "a refused restart stops nothing"
    );

    let data = dir.path().to_owned();
    let app = tokio::spawn(async move {
        running.lifecycle.stopped().await;
        running.shutdown().await;
        goat2_host::server::start_with_engine(
            cfg(&data, HostOwner::App),
            Some(Arc::new(holding_engine())),
        )
        .await
        .unwrap()
    });
    let (code, answer) = restart_async(dir.path(), home.path(), &["--force"]).await;
    assert_eq!(code, 0, "{answer}");
    assert_eq!(answer["startedBy"], "app", "{answer}");
    assert_eq!(answer["interruptedThreads"], 1, "{answer}");
    let next = app.await.unwrap();
    assert_ne!(next.instance, first);
    next.shutdown().await;
}

/// This test process is the host, so the command runs inside it: nobody would be left to start the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_without_a_manager_is_not_restarted_from_inside_itself() {
    let (dir, home) = (private_tempdir(), private_tempdir());
    let running = goat2_host::server::start_with_engine(
        cfg(dir.path(), HostOwner::Service),
        Some(Arc::new(holding_engine())),
    )
    .await
    .unwrap();
    let (code, answer) = restart_async(dir.path(), home.path(), &["--force"]).await;
    assert_eq!(
        (code, answer["code"].as_str()),
        (1, Some("inside_host")),
        "{answer}"
    );
    assert!(!running.lifecycle.stopping());
    running.shutdown().await;
}

#[test]
fn a_process_that_does_not_answer_as_the_recorded_host_is_left_alone() {
    let (dir, home) = (private_tempdir(), private_tempdir());
    let (code, answer) = restart(dir.path(), home.path(), &["--force"]);
    assert_eq!(
        (code, answer["code"].as_str()),
        (1, Some("host_not_running")),
        "{answer}"
    );

    let mut bystander = Command::new("sleep").arg("60").spawn().unwrap();
    let unused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = unused.local_addr().unwrap().port();
    drop(unused);
    let stale = HostJson {
        pid: bystander.id(),
        port,
        instance: "gone".into(),
        owner: HostOwner::Service,
        token: Some("t".into()),
        data_dir: dir.path().display().to_string(),
        ..HostJson::default()
    };
    write_host_json(&dir.path().join("host.json"), &stale).unwrap();
    let (code, answer) = restart(dir.path(), home.path(), &["--force"]);
    let alive = bystander.try_wait().unwrap().is_none();
    bystander.kill().unwrap();
    bystander.wait().unwrap();
    assert_eq!(
        (code, answer["code"].as_str()),
        (1, Some("host_not_proven")),
        "{answer}"
    );
    assert!(alive, "a process that is not the host was ended");
}
