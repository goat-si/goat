//! goat2 provider commands of the real binary against real in-process hosts, each on its own scratch data folder: this
//! machine, a second one reached over an in-memory Pen 2 link, sign-ins that end well, end on an account another entry
//! uses, or need something typed at a terminal. Cases a real host cannot show are in goat2-host-cli
//! (cli/domains/provider_cmd_tests.rs).
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::{BTreeSet, HashMap};
use std::io::{Read as _, Write as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, MachineRef, ProviderAuthResponse, ProviderAuthState, ProviderProbeResult,
};
use goat2_engine_api::{EngineError, EngineFactory, ProviderTarget};
use goat2_host::api::WsHost;
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::core::Host;
use goat2_host::pen_links::{Bindings, PeerTransport, PenLinks, PenLinksConfig, TransportFuture};
use goat2_host::remote_links::RemoteLinks;
use goat2_host::server::Running;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers};
use goat2_mesh::pen::{ServiceTarget, SnapshotMember};
use serde_json::{Value, json};
use tokio::sync::mpsc;

mod remote_settings_support;
use remote_settings_support::{BoundHost, LoopbackDialer, TestHost, open_test_host};

const TOKEN: &str = "provider-cli-ui-token";
const SIGN_IN_PAGE: &str = "https://auth.openai.com/oauth/authorize?client_id=goat&state=state-1";
const TYPED_KEY: &str = "typed-secret-0f3a9c";
const ANA: &str = "ana@example.com";
const BEA: &str = "bea@example.com";

/// Codex without a process: who is signed in where, and one sign-in step that the test finishes or answers.
#[derive(Default)]
struct Accounts {
    signed_in: Mutex<HashMap<String, String>>,
    /// The interaction the next sign-in waits on, and the account it ends on.
    step: Mutex<Option<(Value, String)>>,
    flows: Mutex<HashMap<String, (String, mpsc::UnboundedSender<ProviderAuthState>)>>,
    typed: Mutex<Vec<String>>,
    cancelled: Mutex<Vec<String>>,
    logouts: Mutex<Vec<String>>,
}

fn flow_state(
    id: &str,
    phase: &str,
    flow: Option<&str>,
    step: Option<&Value>,
) -> ProviderAuthState {
    let mut state = json!({
        "instanceId": id, "phase": phase, "flowId": flow, "authorizationUrl": null, "expiresAt": null,
        "message": null,
    });
    if let Some(step) = step {
        state["interaction"] = step.clone();
        if step["type"] != "credentials" {
            state["authorizationUrl"] = SIGN_IN_PAGE.into();
        }
    }
    serde_json::from_value(state).unwrap()
}

impl Accounts {
    fn sign_in(&self, id: &str, email: &str) {
        let mut signed_in = self.signed_in.lock().unwrap();
        signed_in.insert(id.to_owned(), email.to_owned());
    }
    fn who(&self, id: &str) -> Option<String> {
        self.signed_in.lock().unwrap().get(id).cloned()
    }
    fn next_sign_in(&self, step: Value, email: &str) {
        *self.step.lock().unwrap() = Some((step, email.to_owned()));
    }
    /// The person finished in the browser.
    async fn browser_done(&self, id: &str) {
        let (flow, updates) = eventually("the sign-in started", || {
            self.flows.lock().unwrap().remove(id)
        })
        .await;
        let email = self.step.lock().unwrap().as_ref().unwrap().1.clone();
        self.sign_in(id, &email);
        updates
            .send(flow_state(id, "succeeded", Some(&flow), None))
            .unwrap();
    }
}

#[async_trait::async_trait]
impl EngineFactory for Accounts {
    async fn start(
        &self,
        _spec: goat2_engine_api::SessionSpec,
    ) -> Result<goat2_engine_api::EngineHandle, EngineError> {
        Err(EngineError::Unsupported("start".into()))
    }
    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        goat2_host::engine::codex::codex_capabilities()
    }
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        let auth = match self.who(target.instance_id.as_str()) {
            Some(email) => json!({"status": "authenticated", "email": email}),
            None => json!({"status": "unauthenticated"}),
        };
        Ok(serde_json::from_value(json!({
            "installed": true, "version": "1.0.0", "status": "ready", "auth": auth, "models": [],
            "checkedAt": "2026-12-23T00:00:00Z",
        }))
        .unwrap())
    }
    /// Codex names the account with its limits; the host tells accounts of one email apart by it.
    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        _options: &goat2_engine_api::ProbeOptions,
    ) -> Result<goat2_engine_api::ProbeOutcome, EngineError> {
        let probe = self.probe_instance(target).await?;
        let usage = match self.who(target.instance_id.as_str()) {
            Some(email) => goat2_engine_api::ProbeUsageUpdate::Snapshot(
                serde_json::from_value(json!({
                    "providerInstanceId": target.instance_id, "accountId": email,
                    "checkedAt": "2026-12-23T00:00:00Z",
                    "windows": [
                        {"id": "five_hour", "kind": "session", "label": "Session", "usedPercent": 25.0},
                        {"id": "weekly", "kind": "weekly", "label": "Weekly", "usedPercent": 60.0},
                    ],
                }))
                .unwrap(),
            ),
            None => goat2_engine_api::ProbeUsageUpdate::Unchanged,
        };
        Ok(goat2_engine_api::ProbeOutcome { probe, usage })
    }
    async fn auth_start(
        &self,
        target: &ProviderTarget,
        _method: Option<String>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        let id = target.instance_id.as_str();
        // As a real driver: no two sign-ins share an id.
        let flow = format!("flow-{}", uuid());
        let step = self.step.lock().unwrap().as_ref().unwrap().0.clone();
        let mut flows = self.flows.lock().unwrap();
        flows.insert(id.to_owned(), (flow.clone(), updates));
        Ok(flow_state(id, "waiting", Some(&flow), Some(&step)))
    }
    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        _interaction_id: &str,
        response: ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        let id = target.instance_id.as_str();
        self.typed.lock().unwrap().push(match response {
            ProviderAuthResponse::Credentials { values } => values
                .into_iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect(),
            ProviderAuthResponse::Terminal { data, .. } => data,
            ProviderAuthResponse::Browser { .. } => "consent".to_owned(),
        });
        let email = self.step.lock().unwrap().as_ref().unwrap().1.clone();
        self.sign_in(id, &email);
        self.flows.lock().unwrap().remove(id);
        Ok(flow_state(id, "succeeded", Some(flow_id), None))
    }
    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let id = target.instance_id.as_str();
        self.cancelled.lock().unwrap().push(id.to_owned());
        self.flows.lock().unwrap().remove(id);
        Ok(flow_state(id, "cancelled", Some(flow_id), None))
    }
    async fn auth_logout(&self, target: &ProviderTarget) -> Result<ProviderAuthState, EngineError> {
        let id = target.instance_id.as_str();
        self.logouts.lock().unwrap().push(id.to_owned());
        self.signed_in.lock().unwrap().remove(id);
        Ok(flow_state(id, "idle", None, None))
    }
}

async fn eventually<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let until = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(tokio::time::Instant::now() < until, "never: {what}"); // discipline-allow: test-wall-clock bounded wait for a state
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep polling step of that bounded wait
    }
}

/// A running host on its own data folder, with the codex accounts codex (signed in as Ana) and codex-2 (Work, signed
/// in as Bea).
struct Here {
    dir: tempfile::TempDir,
    running: Running,
    accounts: Arc<Accounts>,
}

async fn here() -> Here {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let accounts = Arc::new(Accounts::default());
    accounts.sign_in("codex", ANA);
    accounts.sign_in("codex-2", BEA);
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some(TOKEN.into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(cfg, Some(accounts.clone()))
        .await
        .unwrap_or_else(|why| panic!("the scratch host did not start: {why}"));
    let here = Here {
        dir,
        running,
        accounts,
    };
    add(&here.running.host, "codex-2", Some("Work")).await;
    here.refreshed().await;
    here
}

async fn add(host: &Host, id: &str, alias: Option<&str>) {
    let mut frame = json!({
        "type": "set_provider_instance", "reqId": id, "clientRequestId": format!("add-{id}"),
        "instanceId": id, "driver": "codex", "enabled": true,
    });
    if let Some(alias) = alias {
        frame["displayName"] = alias.into();
    }
    host.command(serde_json::from_value(frame).unwrap())
        .await
        .unwrap();
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Run {
    #[track_caller]
    fn ok(self) -> String {
        assert_eq!(self.code, 0, "{}\n{}", self.stdout, self.stderr);
        self.stdout.trim_end().to_owned()
    }
    #[track_caller]
    fn json(&self) -> Value {
        serde_json::from_str(self.stdout.trim())
            .unwrap_or_else(|why| panic!("{why}: {}\n{}", self.stdout, self.stderr))
    }
}

impl Here {
    fn command(&self, args: &[&str]) -> std::process::Command {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_goat2"));
        command.args(args).arg("--data-dir").arg(self.dir.path());
        // The CLI never inherits the identity of a GOAT host or thread this test runs under (AGENTS.md,
        // self-hosting isolation), and opens nothing on this machine's desktop.
        goat2_engine_api::process::scrub_host_runtime_env(&mut command);
        for name in goat2_host::cli::domains::auth_cmd::THREAD_CREDENTIAL_ENV_VARS {
            command.env_remove(name);
        }
        command.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
        command
    }
    async fn run(&self, args: &[&str]) -> Run {
        self.finish(self.command(args)).await
    }
    async fn finish(&self, command: std::process::Command) -> Run {
        let mut command = tokio::process::Command::from(command);
        command.stdin(Stdio::null()).kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(60), command.output())
            .await
            .expect("goat2 did not end")
            .unwrap();
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }
    /// [Self::finish] with a person who acts once standard error shows text. Nobody can finish a sign-in in the browser
    /// before its page is shown, and the state of one that ended earlier can reach goat2 before the answer that names
    /// the page, which then never shows it.
    async fn finish_after(
        &self,
        command: std::process::Command,
        text: &str,
        act: impl Future<Output = ()>,
    ) -> Run {
        use tokio::io::AsyncReadExt as _;
        let mut command = tokio::process::Command::from(command);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let mut errors = child.stderr.take().unwrap();
        let read = async {
            let mut read = Vec::new();
            while !String::from_utf8_lossy(&read).contains(text) {
                let more = errors.read_buf(&mut read).await.unwrap();
                let shown = String::from_utf8_lossy(&read);
                assert_ne!(more, 0, "goat2 never showed {text}: {shown}");
            }
            act.await;
            errors.read_to_end(&mut read).await.unwrap();
            read
        };
        let ended = async { tokio::join!(child.wait_with_output(), read) };
        let (output, errors) = tokio::time::timeout(Duration::from_secs(60), ended)
            .await
            .expect("goat2 did not end");
        let output = output.unwrap();
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&errors).into_owned(),
        }
    }
    /// The answer of args with --json, which must have ended well.
    async fn json(&self, args: &[&str]) -> Value {
        let run = self.run(&[args, &["--json"]].concat()).await;
        assert_eq!(run.code, 0, "{args:?}: {}\n{}", run.stdout, run.stderr);
        let answer = run.json();
        assert_eq!(answer["status"], "ok", "{answer}");
        answer
    }
    /// The code of a command that fails, with --json.
    async fn refused(&self, args: &[&str]) -> (String, String) {
        let run = self.run(&[args, &["--json"]].concat()).await;
        assert_eq!(run.code, 1, "{args:?}: {}\n{}", run.stdout, run.stderr);
        let answer = run.json();
        assert_eq!(answer["status"], "error", "{answer}");
        let text = |key: &str| answer[key].as_str().unwrap().to_owned();
        (text("code"), text("message"))
    }
    fn settings(&self) -> goat2_contracts::HostSettings {
        self.running.host.settings_store().get()
    }
    async fn refreshed(&self) {
        let frame = json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": uuid()});
        let host = &self.running.host;
        host.command(serde_json::from_value::<ClientFrame>(frame).unwrap())
            .await
            .unwrap();
    }
}

fn uuid() -> String {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    format!("test-request-{n}")
}

fn row<'a>(answer: &'a Value, id: &str) -> &'a Value {
    let rows = answer["providers"].as_array().unwrap();
    rows.iter()
        .find(|r| r["instanceId"] == id)
        .unwrap_or_else(|| panic!("{id}: {answer}"))
}

fn alias_of(host: &Host, id: &str) -> Option<String> {
    host.provider_registry().instance(id)?.display_name
}

/// goat2 with a person at a terminal: what it writes to the terminal is read here, and lines are typed into it.
struct Terminal {
    screen: Arc<Mutex<String>>,
    keyboard: std::fs::File,
    child: tokio::process::Child,
    reader: std::thread::JoinHandle<()>,
}

impl Terminal {
    fn open(mut command: std::process::Command) -> Self {
        let (mut master, mut slave) = (0, 0);
        // SAFETY: out-pointers to locals; no name buffer, termios or size.
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        // SAFETY: openpty returned two open descriptors that nothing else owns.
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        // SAFETY: fcntl on an owned descriptor, so the child does not hold the terminal's other end.
        unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        command
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave))
            .stdout(Stdio::piped());
        let mut command = tokio::process::Command::from(command);
        let child = command.kill_on_drop(true).spawn().unwrap();
        drop(command);
        let keyboard = std::fs::File::from(master);
        let mut reader = keyboard.try_clone().unwrap();
        let screen = Arc::new(Mutex::new(String::new()));
        let shown = screen.clone();
        let thread = std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buffer) {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&buffer[..n]).into_owned();
                shown.lock().unwrap().push_str(&text);
            }
        });
        Self {
            screen,
            keyboard,
            child,
            reader: thread,
        }
    }
    async fn sees(&self, text: &str) {
        let screen = &self.screen;
        eventually(text, || screen.lock().unwrap().contains(text).then_some(())).await;
    }
    fn types(&mut self, line: &str) {
        self.keyboard
            .write_all(format!("{line}\n").as_bytes())
            .unwrap();
    }
    /// The exit code, standard output and everything the terminal showed.
    async fn ends(self) -> Run {
        let output = tokio::time::timeout(Duration::from_secs(30), self.child.wait_with_output())
            .await
            .expect("goat2 did not end")
            .unwrap();
        // The terminal ends with its last writer: everything goat2 wrote was read then.
        let read = tokio::task::spawn_blocking(move || self.reader.join());
        tokio::time::timeout(Duration::from_secs(30), read)
            .await
            .expect("the terminal stayed open")
            .unwrap()
            .unwrap();
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: self.screen.lock().unwrap().clone(),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_shows_each_account_of_this_machine() {
    let here = here().await;
    let host = &here.running.host;
    let answer = here.json(&["provider", "list"]).await;
    let (first, second) = (row(&answer, "codex"), row(&answer, "codex-2"));
    assert_eq!((&first["slot"], &second["slot"]), (&json!(1), &json!(2)));
    assert_eq!(
        (&first["isDefault"], &second["isDefault"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(second["alias"], "Work");
    assert_eq!(second["account"], json!({"status": "open"}));
    assert_eq!(second["usage"]["fiveHour"]["usedPercent"], 25.0);
    assert_eq!(second["usage"]["weekly"]["usedPercent"], 60.0);
    let people = here.run(&["provider", "list"]).await.ok();
    assert!(
        people.contains("Work") && people.contains("25%"),
        "{people}"
    );
    // Nobody is named by address in what an agent may read.
    assert!(!people.contains(BEA) && !answer.to_string().contains(BEA));
    assert_eq!(host.settings_store().get().driver_default_accounts.len(), 0);
    here.running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn add_rename_use_pause_order_and_remove_change_only_what_they_name() {
    let here = here().await;
    let host = here.running.host.clone();

    let added = here
        .json(&["provider", "add", "codex", "--alias", "Client"])
        .await;
    let account = json!({"instanceId": "codex-3", "driver": "codex", "alias": "Client"});
    assert_eq!(
        (&added["added"], &added["account"]),
        (&json!(true), &account)
    );
    assert_eq!(alias_of(&host, "codex-3").as_deref(), Some("Client"));
    let (code, why) = here
        .refused(&["provider", "add", "codex", "--alias", "client"])
        .await;
    assert_eq!(code, "alias_in_use", "{why}");
    assert!(why.contains("codex-3"), "{why}");
    let (code, why) = here
        .refused(&["provider", "add", "nothing", "--alias", "x"])
        .await;
    assert_eq!(code, "unknown_driver", "{why}");
    assert!(why.contains("codex"), "{why}");

    let named = here
        .json(&["provider", "rename", "codex:client", "Client B"])
        .await;
    assert_eq!(named["account"]["alias"], "Client B");
    assert_eq!(named["previousAlias"], "Client");
    assert_eq!(alias_of(&host, "codex-3").as_deref(), Some("Client B"));
    assert_eq!(alias_of(&host, "codex-2").as_deref(), Some("Work"));

    let used = here.json(&["provider", "use", "codex", "work"]).await;
    assert_eq!(used["driver"], "codex");
    assert_eq!(used["defaultAccount"]["instanceId"], "codex-2");
    assert_eq!(here.settings().driver_default_accounts["codex"], "codex-2");

    let paused = here.json(&["provider", "pause", "codex-3", "--on"]).await;
    assert_eq!(
        (&paused["paused"], &paused["account"]["instanceId"]),
        (&json!(true), &json!("codex-3"))
    );
    assert_eq!(here.settings().paused_accounts["codex"], ["codex-3"]);
    let (code, _) = here.refused(&["provider", "use", "codex", "codex-3"]).await;
    assert_eq!(code, "account_paused");
    let resumed = here
        .run(&["provider", "pause", "codex:Client B", "--off"])
        .await
        .ok();
    assert!(resumed.contains("codex-3"), "{resumed}");
    assert!(here.settings().paused_accounts.is_empty());

    let ordered = here
        .json(&["provider", "order", "codex", "codex-3,Work"])
        .await;
    assert_eq!(ordered["order"], json!(["codex-3", "codex-2"]));
    assert_eq!(
        here.settings().provider_account_order["codex"],
        ["codex-3", "codex-2"]
    );

    // Without a terminal nobody can be asked.
    let (code, why) = here.refused(&["provider", "remove", "codex-3"]).await;
    assert_eq!(code, "confirmation_required");
    assert!(why.contains("--yes"), "{why}");
    let (code, _) = here
        .refused(&["provider", "remove", "codex", "--yes"])
        .await;
    assert_ne!(code, "confirmation_required");
    let mut asked = Terminal::open(here.command(&["provider", "remove", "codex-3"]));
    asked.sees("[y/N]").await;
    asked.types("n");
    let kept = asked.ends().await;
    assert_eq!(kept.code, 1, "{}", kept.stderr);
    assert!(kept.stderr.contains("Client B"), "{}", kept.stderr);
    assert!(host.provider_registry().instance("codex-3").is_some());
    let mut asked = Terminal::open(here.command(&["provider", "remove", "codex-3"]));
    asked.sees("[y/N]").await;
    asked.types("y");
    asked.ends().await.ok();
    assert!(host.provider_registry().instance("codex-3").is_none());
    let removed = here
        .json(&["provider", "remove", "codex:Work", "--yes"])
        .await;
    assert_eq!(
        (&removed["removed"], &removed["account"]["instanceId"]),
        (&json!(true), &json!("codex-2"))
    );
    assert!(host.provider_registry().instance("codex-2").is_none());
    assert!(host.provider_registry().instance("codex").is_some());

    // The commands from before.
    here.run(&["provider", "disable", "codex"]).await.ok();
    assert_eq!(
        row(&here.json(&["provider", "list"]).await, "codex")["account"],
        json!({"status": "off"})
    );
    here.run(&["provider", "enable", "codex"]).await.ok();
    here.running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn policy_prints_the_present_values_and_changes_only_the_named_ones() {
    let here = here().await;
    let before = here.json(&["provider", "policy"]).await;
    let shown = json!({
        "autoSwitch": true, "excludeApiKeys": true, "codexCredits": false, "passiveOnly": true, "sessionSwitch": "restart",
    });
    assert_eq!(before["policy"], shown);
    let changed = here
        .json(&[
            "provider",
            "policy",
            "--auto-switch",
            "off",
            "--passive-only=off",
            "--session-switch",
            "keep",
        ])
        .await;
    let shown = json!({
        "autoSwitch": false, "excludeApiKeys": true, "codexCredits": false, "passiveOnly": false,
        "sessionSwitch": "keep",
    });
    assert_eq!(changed["policy"], shown);
    let stored = here.settings();
    assert!(!stored.automatic_account_switching && stored.claude_oauth_usage_checks);
    assert!(stored.exclude_api_keys_from_auto_switch && !stored.codex_allow_extra_credits);
    here.json(&[
        "provider",
        "policy",
        "--codex-credits",
        "on",
        "--exclude-api-keys",
        "off",
        "--passive-only",
        "on",
    ])
    .await;
    let stored = here.settings();
    assert!(stored.codex_allow_extra_credits && !stored.exclude_api_keys_from_auto_switch);
    assert!(!stored.automatic_account_switching && !stored.claude_oauth_usage_checks);
    let people = here.run(&["provider", "policy"]).await.ok();
    assert!(
        people.lines().count() >= 5 && people.contains("keep"),
        "{people}"
    );
    here.running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn logout_signs_out_one_account_and_names_the_new_default_only_when_it_moved() {
    let here = here().await;
    add(&here.running.host, "codex-3", Some("Spare")).await;
    here.accounts.sign_in("codex-3", "cy@example.com");
    here.refreshed().await;
    let out = here.json(&["provider", "logout", "codex:spare"]).await;
    assert_eq!(
        (&out["signedOut"], &out["defaultMoved"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(*here.accounts.logouts.lock().unwrap(), ["codex-3"]);
    here.run(&["provider", "use", "codex", "Work"]).await.ok();
    let out = here.run(&["provider", "logout", "codex-2"]).await.ok();
    assert!(out.contains("codex-2") && out.contains("new work"), "{out}");
    assert_eq!(
        *here.accounts.logouts.lock().unwrap(),
        ["codex-3", "codex-2"]
    );
    assert_eq!(
        here.accounts.who("codex").as_deref(),
        Some(ANA),
        "the other account stays"
    );
    let default = here.json(&["provider", "list"]).await;
    assert_eq!(row(&default, "codex")["isDefault"], true);
    here.running.shutdown().await;
}

fn browser() -> Value {
    json!({"type": "browser", "id": "page", "url": SIGN_IN_PAGE, "requiresConsent": false})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_follows_the_sign_in_until_the_check_of_the_account_ends() {
    let here = here().await;
    here.accounts.next_sign_in(browser(), "dee@example.com");
    let args = ["provider", "add", "codex", "--login", "--json"];
    let done = here.accounts.browser_done("codex-3");
    let run = here
        .finish_after(here.command(&args), SIGN_IN_PAGE, done)
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    let answer = run.json();
    assert_eq!(
        (&answer["added"], &answer["signedIn"]),
        (&json!(true), &json!(true))
    );
    // Nobody named it: it goes by its own sign-in, which is never stored as a typed name.
    assert_eq!(
        answer["account"],
        json!({"instanceId": "codex-3", "driver": "codex", "alias": null, "accountName": "d•••@example.com"})
    );
    assert_eq!(alias_of(&here.running.host, "codex-3"), None);
    // The host had finished its check when the command ended.
    let flow = |id: &str| {
        let list = here.running.host.current_providers().unwrap();
        let entry = list.iter().find(|p| p.instance_id.as_str() == id).cloned();
        entry.unwrap().auth_flow.unwrap().phase
    };
    assert_eq!(
        flow("codex-3"),
        goat2_contracts::ProviderAuthPhase::Succeeded
    );

    let code =
        json!({"type": "deviceCode", "id": "code", "url": SIGN_IN_PAGE, "userCode": "WXYZ-1234"});
    here.accounts.next_sign_in(code, "dee@example.com");
    let command = here.command(&["provider", "login", "codex-3"]);
    let done = here.accounts.browser_done("codex-3");
    let run = here.finish_after(command, "WXYZ-1234", done).await;
    assert!(run.ok().contains("codex-3"));
    here.running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_on_an_account_another_entry_uses_names_that_entry_and_fails() {
    let here = here().await;
    add(&here.running.host, "codex-3", Some("Copy")).await;
    here.refreshed().await;
    here.accounts.next_sign_in(browser(), BEA);
    let (run, ()) = tokio::join!(
        here.run(&["provider", "login", "codex-3"]),
        here.accounts.browser_done("codex-3")
    );
    assert_eq!(run.code, 1, "{}\n{}", run.stdout, run.stderr);
    assert!(
        run.stderr.contains("error[duplicate_account]"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("Work") && run.stderr.contains("codex-2"),
        "{}",
        run.stderr
    );
    assert!(!run.stderr.contains(BEA), "{}", run.stderr);
    let args = ["provider", "login", "codex-3", "--json"];
    let (run, ()) = tokio::join!(here.run(&args), here.accounts.browser_done("codex-3"));
    assert_eq!(
        (run.code, &run.json()["code"]),
        (1, &json!("duplicate_account"))
    );
    assert_eq!(here.accounts.who("codex-2").as_deref(), Some(BEA));
    here.running.shutdown().await;
}

fn api_key() -> Value {
    json!({"type": "credentials", "id": "key", "fields": [{"name": "apiKey", "label": "API key", "secret": true}]})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_is_typed_at_a_terminal_and_never_shown() {
    let here = here().await;
    here.accounts.next_sign_in(api_key(), "dee@example.com");
    let mut terminal = Terminal::open(here.command(&["provider", "login", "codex:work"]));
    terminal.sees("API key").await;
    terminal.types(TYPED_KEY);
    let run = terminal.ends().await;
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(!run.stderr.contains(TYPED_KEY) && !run.stdout.contains(TYPED_KEY));
    assert_eq!(
        *here.accounts.typed.lock().unwrap(),
        [format!("apiKey={TYPED_KEY}")]
    );

    // Nobody can type outside a thread: the sign-in is cancelled. Inside an agent thread shell,
    // the flow is preserved and handed off non-destructively with exit code 2 (`needs_person`).
    let (code, why) = here.refused(&["provider", "login", "codex-2"]).await;
    assert_eq!(code, "interactive_terminal_required", "{why}");
    assert_eq!(*here.accounts.cancelled.lock().unwrap(), ["codex-2"]);
    let mut in_a_thread = here.command(&["provider", "login", "codex-2"]);
    in_a_thread.env("GOAT_THREAD_ID", "thr_test");
    let run = Terminal::open(in_a_thread).ends().await;
    assert_eq!(run.code, 2, "stdout={} stderr={}", run.stdout, run.stderr);
    assert!(
        run.stdout.contains("Sign-in needs a person for") && run.stdout.contains("--resume"),
        "stdout={} stderr={}",
        run.stdout,
        run.stderr
    );
    assert_eq!(
        *here.accounts.cancelled.lock().unwrap(),
        ["codex-2"],
        "thread handoff must not cancel the active sign-in flow"
    );
    here.running.shutdown().await;
}

/// Claude's own sign-in: a page to open, and a code that page may show to type back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_code_the_page_shows_is_typed_back_hidden_and_the_browser_alone_is_enough() {
    let here = here().await;
    let step = json!({"type": "terminal", "id": "tty", "output": "Paste code here if prompted > ", "outputOffset": 0});
    here.accounts.next_sign_in(step, "dee@example.com");
    let mut terminal = Terminal::open(here.command(&["provider", "login", "codex-2"]));
    terminal.sees(SIGN_IN_PAGE).await;
    terminal.types(TYPED_KEY);
    let run = terminal.ends().await;
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(!run.stderr.contains(TYPED_KEY), "{}", run.stderr);
    assert_eq!(
        *here.accounts.typed.lock().unwrap(),
        [format!("{TYPED_KEY}\r")]
    );
    let args = ["provider", "login", "codex-2"];
    let (run, ()) = tokio::join!(here.run(&args), here.accounts.browser_done("codex-2"));
    run.ok();
    here.running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_cancels_the_sign_in_on_the_host() {
    let here = here().await;
    here.accounts.next_sign_in(api_key(), "dee@example.com");
    let terminal = Terminal::open(here.command(&["provider", "login", "codex-2"]));
    terminal.sees("API key").await;
    let pid = terminal.child.id().unwrap() as libc::pid_t;
    // SAFETY: the unreaped child this test started.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGINT) }, 0);
    let run = terminal.ends().await;
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stderr.contains("sign_in_cancelled"), "{}", run.stderr);
    assert_eq!(*here.accounts.cancelled.lock().unwrap(), ["codex-2"]);
    here.running.shutdown().await;
}

/// The person began this sign-in in the app. The command follows it and leaves it alone when it cannot help.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_begun_elsewhere_is_followed_and_never_cancelled() {
    let here = here().await;
    here.accounts.next_sign_in(api_key(), "dee@example.com");
    let start = json!({"type": "provider_auth_start", "reqId": "r", "clientRequestId": uuid(), "instanceId": "codex-2"});
    let host = &here.running.host;
    host.command(serde_json::from_value::<ClientFrame>(start).unwrap())
        .await
        .unwrap();
    let (code, _) = here.refused(&["provider", "login", "codex-2"]).await;
    assert_eq!(code, "interactive_terminal_required");
    let terminal = Terminal::open(here.command(&["provider", "login", "codex-2"]));
    terminal.sees("already running").await;
    terminal.sees("API key").await;
    let pid = terminal.child.id().unwrap() as libc::pid_t;
    // SAFETY: the unreaped child this test started.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGINT) }, 0);
    let run = terminal.ends().await;
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stderr.contains("goes on"), "{}", run.stderr);
    assert!(here.accounts.cancelled.lock().unwrap().is_empty());
    let terminal = Terminal::open(here.command(&["provider", "login", "codex-2"]));
    terminal.sees("API key").await;
    here.accounts.browser_done("codex-2").await;
    let run = terminal.ends().await;
    run.ok();
    here.running.shutdown().await;
}

/// A program that keeps its arguments and what it reads, standing in for Aside or the desktop's browser opener.
fn stand_in(dir: &Path, name: &str) -> (PathBuf, PathBuf) {
    std::fs::create_dir_all(dir).unwrap();
    let (args, input) = (
        dir.join(format!("{name}.args")),
        dir.join(format!("{name}.stdin")),
    );
    let program = dir.join(name);
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\ncat > '{}'\n",
        args.display(),
        input.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    (args, input)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_opens_in_aside_or_the_browser_when_asked_and_a_thread_sees_only_its_origin() {
    let here = here().await;
    let home = tempfile::tempdir().unwrap();
    here.accounts.next_sign_in(browser(), "dee@example.com");
    let (args, input) = stand_in(&home.path().join(".local/bin"), "aside");
    let mut command = here.command(&["provider", "login", "codex-2", "--handoff", "aside"]);
    command
        .env("HOME", home.path())
        .env("GOAT_THREAD_ID", "thr_test");
    let (run, ()) = tokio::join!(here.finish(command), async {
        eventually("Aside got the page", || {
            std::fs::read_to_string(&input)
                .ok()
                .filter(|script| script.contains(SIGN_IN_PAGE))
        })
        .await;
        here.accounts.browser_done("codex-2").await;
    });
    assert!(
        !run.stderr.contains("state-1"),
        "a thread keeps its output: {}",
        run.stderr
    );
    assert!(
        run.stderr.contains("https://auth.openai.com"),
        "{}",
        run.stderr
    );
    run.ok();
    assert_eq!(std::fs::read_to_string(args).unwrap(), "repl\n--file\n-\n");

    // Aside is not there: the sign-in goes on with the address.
    let empty = tempfile::tempdir().unwrap();
    let mut command = here.command(&["provider", "login", "codex-2", "--handoff", "aside"]);
    command.env("HOME", empty.path()).env("PATH", empty.path());
    let done = here.accounts.browser_done("codex-2");
    here.finish_after(command, SIGN_IN_PAGE, done).await.ok();

    if cfg!(not(target_os = "macos")) {
        let bin = home.path().join("bin");
        let (args, _) = stand_in(&bin, "xdg-open");
        let mut command = here.command(&["provider", "login", "codex-2", "--handoff", "browser"]);
        command
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("DISPLAY", ":99");
        let (run, ()) = tokio::join!(here.finish(command), async {
            eventually("the browser was opened", || {
                std::fs::read_to_string(&args)
                    .ok()
                    .filter(|a| a.contains(SIGN_IN_PAGE))
            })
            .await;
            here.accounts.browser_done("codex-2").await;
        });
        run.ok();
    }
    here.running.shutdown().await;
}

const A_NODE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const B_NODE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

/// Every stream this machine opens to the second one reaches that host's real peer router.
struct Streams(mpsc::Sender<(PeerIo, Peer)>);

impl PeerTransport for Streams {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
        let streams = self.0.clone();
        Box::pin(async move {
            let unreachable = goat2_mesh::link::LinkError::Unreachable;
            if target.node_id != B_NODE {
                return Err(unreachable);
            }
            let (client, server) = tokio::io::duplex(1 << 16);
            let peer = Peer {
                node_id: A_NODE.into(),
                name: "Here".into(),
            };
            let sent = streams.send((peer_io(Vec::new(), server), peer)).await;
            sent.map_err(|_| goat2_mesh::link::LinkError::Unreachable)?;
            Ok(Box::pin(client) as PeerIo)
        })
    }
}

/// This machine and a second scratch host, Mac B, in one fleet.
struct Two {
    here: Here,
    b: TestHost,
    dialer: Arc<LoopbackDialer>,
    peers: tokio::task::JoinHandle<()>,
    _links: Arc<PenLinks>,
}

async fn two() -> Two {
    let here = here().await;
    let b = open_test_host("device-b", "Mac B").await;
    let access = PeerAccess::new("node-b");
    let members = ["node-a", "node-b", A_NODE, B_NODE].map(str::to_owned);
    access.set_members(BTreeSet::from(members));
    let (streams, incoming) = mpsc::channel(64);
    // Read in the background after the start.
    let own = eventually("this machine knows its id", || {
        here.running.host.this_machine()
    })
    .await;
    let bound = Arc::new(BoundHost {
        host: b.host.clone(),
        binding: Mutex::new(Some(own.node_id)),
    });
    let peers = tokio::spawn(serve_peers(
        incoming,
        peer_router(bound, access, WsOptions::default()),
    ));
    let dialer = Arc::new(LoopbackDialer {
        streams: streams.clone(),
        expected_device: Mutex::new(Some("device-b".into())),
        online: std::sync::atomic::AtomicBool::new(true),
    });
    let host = &here.running.host;
    host.set_peer_dialer(dialer.clone());
    let sched = host.scheduler().clone();
    let links = PenLinks::with_transport_and_config(
        Arc::new(Streams(streams)),
        A_NODE.to_owned(),
        RemoteLinks::new(),
        Arc::new(Bindings::in_memory()),
        host.identity_alerts().clone(),
        Some(Arc::new(move || sched.touch())),
        PenLinksConfig {
            max_work_links: 0,
            client_gated: false,
            ..PenLinksConfig::default()
        },
    );
    links.set_unlinked_probe_interval(Duration::from_millis(80));
    *host.pen_links_slot().lock().unwrap() = Some(links.clone());
    let member = |node: &str, name: &str| SnapshotMember {
        node_id: node.to_owned(),
        noise_pub: "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY".to_owned(),
        name: name.to_owned(),
        online: true,
    };
    links.sync(&[member(A_NODE, "Here"), member(B_NODE, "Mac B")]);
    eventually("the fleet lists Mac B", || {
        let fleet = WsHost::fleet(host)?.ok()?;
        fleet
            .machines
            .iter()
            .any(|m| m.status.machine.node_id == "device-b")
            .then_some(())
    })
    .await;
    Two {
        here,
        b,
        dialer,
        peers,
        _links: links,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_command_with_a_host_runs_on_that_machine_only() {
    let two = two().await;
    let (here, b) = (&two.here, &two.b.host);
    let before = (here.settings(), alias_of(&here.running.host, "codex-2"));
    let on_b = MachineRef {
        node_id: "device-b".into(),
        name: "Mac B".into(),
    };

    let added = here
        .json(&[
            "provider", "add", "codex", "--alias", "Far", "--host", "mac b",
        ])
        .await;
    assert_eq!(added["machine"], json!(on_b));
    assert_eq!(
        added["account"]["instanceId"], "codex-2",
        "Mac B has only codex"
    );
    assert_eq!(alias_of(b, "codex-2").as_deref(), Some("Far"));
    let hint = here
        .run(&[
            "provider", "add", "codex", "--alias", "Hint", "--host", "Mac B",
        ])
        .await
        .ok();
    assert!(
        hint.contains("goat2 provider login codex-3 --host device-b"),
        "{hint}"
    );
    here.json(&["provider", "remove", "codex-3", "--yes", "--host", "Mac B"])
        .await;
    let listed = here
        .json(&["provider", "list", "--machine", "device-b"])
        .await;
    assert_eq!(row(&listed, "codex-2")["alias"], "Far");
    here.json(&["provider", "use", "codex", "far", "--host", "device-b"])
        .await;
    here.json(&[
        "provider",
        "order",
        "codex",
        "codex-2,codex",
        "--host",
        "MAC B",
    ])
    .await;
    here.json(&["provider", "pause", "codex", "--on", "--host", "Mac B"])
        .await;
    here.json(&["provider", "rename", "codex:far", "Away", "--host", "Mac B"])
        .await;
    here.json(&[
        "provider",
        "policy",
        "--auto-switch",
        "off",
        "--host",
        "Mac B",
    ])
    .await;
    let far = b.settings_store().get();
    assert_eq!(far.driver_default_accounts["codex"], "codex-2");
    assert_eq!(far.provider_account_order["codex"], ["codex-2", "codex"]);
    assert_eq!(far.paused_accounts["codex"], ["codex"]);
    assert_eq!(alias_of(b, "codex-2").as_deref(), Some("Away"));
    assert!(!far.automatic_account_switching);
    let policy = here.json(&["provider", "policy", "--host", "Mac B"]).await;
    assert_eq!(policy["policy"]["autoSwitch"], false);

    // The sign-in runs with Mac B's own driver.
    let fake = &two.b.fake;
    let waiting = flow_state("codex-2", "waiting", Some("flow-b"), Some(&browser()));
    fake.set_provider_setup(Some((Vec::new(), waiting)), None);
    let args = ["provider", "login", "codex:away", "--host", "Mac B"];
    let finished_in_browser = async {
        let updates = fake.auth_updates().expect("Mac B's sign-in started");
        let done = flow_state("codex-2", "succeeded", Some("flow-b"), None);
        updates.send(done).unwrap();
    };
    here.finish_after(here.command(&args), SIGN_IN_PAGE, finished_in_browser)
        .await
        .ok();
    assert!(here.accounts.flows.lock().unwrap().is_empty());
    fake.set_logout_succeeds();
    here.json(&["provider", "logout", "codex-2", "--host", "Mac B"])
        .await;
    assert_eq!(fake.logouts(), 1);
    here.json(&["provider", "remove", "codex-2", "--yes", "--host", "Mac B"])
        .await;
    assert!(b.provider_registry().instance("codex-2").is_none());

    assert!(here.accounts.logouts.lock().unwrap().is_empty());
    assert_eq!(
        (here.settings(), alias_of(&here.running.host, "codex-2")),
        before
    );

    let all = here.json(&["provider", "list", "--all-hosts"]).await;
    let rows = all["hosts"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{all}");
    assert_eq!(
        (&rows[0]["local"], &rows[1]["machine"]),
        (&json!(true), &json!(on_b))
    );
    assert!(rows.iter().all(|r| r["status"] == "ok"), "{all}");
    // Mac B goes away: its row says so and this machine still answers.
    two.dialer
        .online
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let all = here.json(&["provider", "list", "--all-hosts"]).await;
    assert_eq!(all["hosts"][0]["status"], "ok", "{all}");
    assert_eq!(all["hosts"][1]["reason"], "remote_unreachable", "{all}");
    let (code, _) = here
        .refused(&["provider", "use", "codex", "codex", "--host", "Mac B"])
        .await;
    assert_eq!(code, "remote_unreachable");

    two.here.running.shutdown().await;
    two.b.host.shutdown().await;
    two.peers.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_accounts_of_one_alias_are_refused_until_one_is_named_by_id() {
    let here = here().await;
    add(&here.running.host, "codex-3", Some("WORK")).await;
    let (code, why) = here
        .refused(&["provider", "pause", "codex:work", "--on"])
        .await;
    assert_eq!(code, "ambiguous_account", "{why}");
    assert!(why.contains("codex-2") && why.contains("codex-3"), "{why}");
    assert!(here.settings().paused_accounts.is_empty());
    here.json(&["provider", "pause", "codex-3", "--on"]).await;
    assert_eq!(here.settings().paused_accounts["codex"], ["codex-3"]);
    here.running.shutdown().await;
}
