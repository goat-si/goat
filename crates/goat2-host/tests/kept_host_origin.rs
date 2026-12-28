//! "Keep running in the background" (#7655): the host outlives the app that started it and still says which app that was,
//! so that app may replace it later (apps/desktop/src/hostOwnership.ts). A host started as a service names no app, also
//! when it inherits an app's id, so no app may stop it (#7229).
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::config::{EngineChoice, HostConfig, HostOwner};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::server::{HostJson, last_owner_generation, read_host_json, status};
use goat2_host_testkit::private_tempdir;
use serde_json::Value;

const APP: &str = "install-a";

/// A real `goat2-host`, ended with the test.
struct Running(Child);

impl Running {
    /// Started with this app's id in its environment, and answering. owner: `GOAT2_HOST_OWNER`.
    fn start(dir: &Path, args: &[&str], owner: Option<&str>) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_goat2-host"));
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        if let Some(owner) = owner {
            cmd.env("GOAT2_HOST_OWNER", owner);
        }
        let mut running = Self(
            cmd.args(args)
                .env("GOAT2_ENGINE", "fake")
                .env("GOAT2_SHELL_PROBE", "0")
                .env("GOAT2_DATA_DIR", dir)
                .env("GOAT2_HOST_PORT", "0")
                .env("GOAT2_APP_OWNER_ID", APP)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        running.wait_until("the host never answered", |_| {
            status(dir)["running"] == true
        });
        running
    }

    fn exited(&mut self) -> bool {
        self.0.try_wait().unwrap().is_some()
    }

    fn wait_until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !done(self) {
            // discipline-allow: test-wall-clock the bound of a poll on a real host
            assert!(Instant::now() < deadline, "{what}");
            // discipline-allow: test-fixed-sleep bounded poll, never a fixed wait
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn record(dir: &Path) -> HostJson {
    read_host_json(&dir.join("host.json")).expect("host.json")
}

async fn post(host: &HostJson, path: &str, explicit: bool) -> (u16, Value) {
    let mut request = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{}/lifecycle/{path}", host.port))
        .bearer_auth(host.token.as_deref().unwrap())
        .header("x-goat-host-instance", &host.instance)
        .header("x-goat-replacement-version", &host.version);
    if explicit {
        request = request.header("x-goat-explicit-stop", "1");
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or(Value::Null))
}

async fn health(host: &HostJson) -> Value {
    let url = format!("http://127.0.0.1:{}/health", host.port);
    reqwest::get(url).await.unwrap().json().await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_host_outlives_its_app_and_still_names_it() {
    let (dir, control) = (private_tempdir(), private_tempdir());
    let mut kept = Running::start(dir.path(), &[], Some("app"));
    let mut owned = Running::start(control.path(), &[], Some("app"));
    let before = record(dir.path());
    assert_eq!(
        (before.owner, before.owner_id.as_deref()),
        (HostOwner::App, Some(APP))
    );
    assert_eq!(post(&before, "detach", false).await.0, 200);

    // Both apps go. The host that was not kept ends, which shows that the closed stdin was seen.
    drop(kept.0.stdin.take());
    drop(owned.0.stdin.take());
    owned.wait_until("an owned host outlived its app", Running::exited);
    assert!(!kept.exited());

    let after = record(dir.path());
    assert_eq!(after.owner, HostOwner::Service);
    assert_eq!(after.owner_id.as_deref(), Some(APP));
    assert_eq!(
        (
            &after.instance,
            after.pid,
            after.generation,
            after.started_at_ms,
            &after.identity
        ),
        (
            &before.instance,
            before.pid,
            before.generation,
            before.started_at_ms,
            &before.identity
        ),
    );
    let line = last_owner_generation(dir.path()).unwrap();
    assert_eq!(line.owner, format!("app:{APP}"));
    assert_eq!(
        (
            &line.instance,
            line.pid,
            line.generation,
            line.started_at_ms
        ),
        (
            &after.instance,
            after.pid,
            after.generation,
            after.started_at_ms
        ),
    );
    let health = health(&after).await;
    assert_eq!(
        (&health["owner"], &health["ownerId"]),
        (&"service".into(), &APP.into())
    );

    // The app that comes back stops it with the explicit form only.
    let (code, answer) = post(&after, "stop-if-idle", false).await;
    assert_eq!((code, &answer["refused"]), (409, &"detached".into()));
    let (code, answer) = post(&after, "stop-if-idle", true).await;
    assert_eq!(code, 200, "{answer}");
    kept.wait_until("the kept host never stopped", Running::exited);
    assert!(!dir.path().join("host.json").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_started_as_a_service_never_names_an_app() {
    // As an installed unit starts it, and by hand.
    for owner in [Some("service"), None] {
        let dir = private_tempdir();
        let _service = Running::start(dir.path(), &["serve"], owner);
        let host = record(dir.path());
        assert_eq!(
            (host.owner, host.owner_id.as_deref()),
            (HostOwner::Service, None)
        );
        assert_eq!(last_owner_generation(dir.path()).unwrap().owner, "service");
        let health = health(&host).await;
        assert_eq!(
            (&health["owner"], &health["ownerId"]),
            (&"service".into(), &Value::Null)
        );
        // A detach asked of it changes nothing about that.
        assert_eq!(post(&host, "detach", false).await.0, 200);
        assert_eq!(record(dir.path()).owner_id, None);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_host_refuses_the_explicit_idle_stop_while_work_runs() {
    let dir = private_tempdir();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: None,
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: HostOwner::App,
        owner_id: Some(APP.into()),
    };
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake.clone())))
        .await
        .unwrap();
    let thread = running
        .host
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
    let host = record(dir.path());
    assert_eq!(post(&host, "detach", false).await.0, 200);

    let (code, answer) = post(&host, "stop-if-idle", true).await;
    assert_eq!(code, 409, "{answer}");
    assert_eq!(
        (&answer["refused"], &answer["busyThreads"]),
        (&"busy".into(), &1.into())
    );
    assert!(!running.lifecycle.stopping());

    assert!(fake.finish_turn(&thread, "done"));
    let deadline = Instant::now() + Duration::from_secs(30);
    while running.host.busy_threads() > 0 {
        // discipline-allow: test-wall-clock the bound of a poll on a real host
        assert!(Instant::now() < deadline, "the run never finished");
        // discipline-allow: test-fixed-sleep bounded poll, never a fixed wait
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (code, answer) = post(&host, "stop-if-idle", true).await;
    assert_eq!(code, 200, "{answer}");
    running.shutdown().await;
}
