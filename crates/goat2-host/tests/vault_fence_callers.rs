//! Who may change what a provider account runs while the Vault fence is on, over the connections that people, phones, the
//! command line and other machines really use. The fence is the real one, and the provider is a fake.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use goat2_contracts::{ProviderInstallPhase, ProviderInstallState};
use goat2_engine_api::vault_fence::{self, HostFence, VaultFenceSupport, compile_profile};
use goat2_host::config::{EngineChoice, HostConfig, HostOwner};
use goat2_host::phones::Phones;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::peer_io;
use goat2_host::ws::phone::{
    PHONE_WS_PATH, PhoneGate, PhoneServices, phone_router_with_services, serve_phones,
};
use goat2_host_projects::vault_fence::{
    FenceConfig, HostEnv, Running, SessionFence, SessionInput, VaultFence,
};
use goat2_mesh::pen::ServiceClient;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest};

mod remote_settings_support;
use remote_settings_support::{Mesh, TestHost, remote_machine};

const MARK: &str = "VAULT_FENCE_CALLERS_TEST_HOME";

/// The test runs in a process of its own, whose home folder and `PATH` are scratch ones. The fence belongs to the process.
fn run_in(home: &Path, name: &str) {
    let mut again = std::process::Command::new(std::env::current_exe().unwrap());
    goat2_engine_api::process::scrub_host_runtime_env(&mut again);
    for name in ["CODEX_HOME", "CLAUDE_CONFIG_DIR", "USERPROFILE"] {
        again.env_remove(name);
    }
    let output = again
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env("HOME", home)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", home.join("bin").display()),
        )
        .env(MARK, home)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}\n{errors}");
    assert!(text.contains("1 passed"), "{text}");
}

fn file(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "native").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The fence of this process, which goes by the accounts of `host`.
fn turn_on(home: &Path, host: &TestHost) -> Arc<VaultFence> {
    let install = home.join("apps/goat");
    file(&install.join("goat2-host"));
    file(&install.join("goat2-sandbox-exec"));
    let data = std::fs::canonicalize(host.data_dir()).unwrap();
    // The folder of the session below.
    std::fs::create_dir_all(data.join("threads/t1")).unwrap();
    let config = HostConfig {
        data_dir: data.clone(),
        port: 0,
        ui_token: None,
        engine: EngineChoice::Codex,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: HostOwner::App,
        owner_id: None,
    };
    let fence = VaultFence::new(FenceConfig {
        chosen: goat2_host::server::vault_fence_accounts(&config, &data),
        data_dir: data,
        env: HostEnv {
            home: Some(home.to_path_buf()),
            missing_names_stay_open: !cfg!(target_os = "macos"),
            ..HostEnv::default()
        },
        host_program: Some(install.join("goat2-host")),
        probe: Arc::new(|_| Ok(())),
        compile: Arc::new(compile_profile),
        running: Running::new(),
    });
    fence.prepare();
    fence.record_programs();
    vault_fence::install(fence.clone());
    fence
}

/// One open connection to a host.
struct Caller {
    name: &'static str,
    out: std::pin::Pin<Box<dyn Sink<Message, Error = tungstenite::Error>>>,
    from: std::pin::Pin<Box<dyn Stream<Item = Result<Message, tungstenite::Error>>>>,
    count: usize,
}

impl Caller {
    fn new<S>(name: &'static str, socket: tokio_tungstenite::WebSocketStream<S>) -> Self
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + 'static,
    {
        let (out, from) = socket.split();
        Self {
            name,
            out: Box::pin(out),
            from: Box::pin(from),
            count: 0,
        }
    }

    async fn ask(&mut self, mut frame: Value) -> Value {
        self.count += 1;
        let id = format!("{}-{}", self.name, self.count);
        frame["reqId"] = json!(id);
        frame["clientRequestId"] = json!(id);
        let text = Message::text(frame.to_string());
        self.out.send(text).await.unwrap();
        let answer = async {
            while let Some(Ok(message)) = self.from.next().await {
                let Message::Text(text) = message else {
                    continue;
                };
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["reqId"] == json!(id) {
                    return value;
                }
            }
            panic!("the connection of {} ended", self.name);
        };
        tokio::time::timeout(Duration::from_secs(20), answer)
            .await
            .unwrap_or_else(|_| panic!("no answer for {}", self.name))
    }
}

async fn socket(name: &'static str, url: &str, headers: &[(&'static str, &str)]) -> Caller {
    let mut request = url.into_client_request().unwrap();
    for (name, value) in headers {
        request.headers_mut().insert(*name, value.parse().unwrap());
    }
    let (socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    Caller::new(name, socket)
}

async fn phone(host: &TestHost) -> Caller {
    let client = ServiceClient {
        id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        noise_pub: "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY".into(),
        account_verified: false,
    };
    let phones = Arc::new(Phones::in_memory());
    phones.add_phone_for_test(&client.id, &client.noise_pub);
    let (streams, waiting) = tokio::sync::mpsc::channel(1);
    let router = phone_router_with_services(
        Arc::new(host.host.clone()),
        phones,
        PhoneGate::new(),
        WsOptions::default(),
        PhoneServices::default(),
    );
    tokio::spawn(serve_phones(waiting, router));
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let stream = (peer_io(Vec::new(), theirs), client);
    streams.send(stream).await.unwrap();
    let url = format!("ws://pen{PHONE_WS_PATH}");
    let (socket, _) = tokio_tungstenite::client_async(url, ours).await.unwrap();
    Caller::new("phone", socket)
}

fn change(id: &str, config: Value) -> Value {
    json!({
        "type": "set_provider_instance", "instanceId": id, "driver": "codex", "enabled": true, "config": config,
    })
}

fn on_b(mut frame: Value) -> Value {
    frame["machine"] = remote_machine();
    frame
}

fn reason(answer: &Value) -> &str {
    assert_eq!(answer["ok"], false, "{answer}");
    answer["error"]["reason"].as_str().unwrap()
}

fn allowed(answer: &Value) -> &Value {
    assert_eq!(answer["ok"], true, "{answer}");
    &answer["value"]
}

/// Refused because of the fence, with the place where a person can do it.
fn refused(answer: &Value) {
    assert_eq!(reason(answer), "not_allowed", "{answer}");
    let text = answer["error"]["message"].as_str().unwrap();
    assert!(text.contains("own window"), "{answer}");
    assert!(!text.contains("/own/"), "{answer}");
}

fn saved(host: &TestHost) -> Vec<u8> {
    std::fs::read(host.data_dir().join("provider-instances.json")).unwrap_or_default()
}

async fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    for _ in 0..500 {
        if is_so() {
            return;
        }
        // discipline-allow: test-fixed-sleep bounded poll
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what} did not happen");
}

fn codex_install(host: &TestHost) -> Option<ProviderInstallState> {
    let list = goat2_host::api::WsHost::current_providers(&host.host)?;
    let codex = list
        .iter()
        .find(|entry| entry.instance_id.as_str() == "codex")?;
    codex.install.clone()
}

/// The driver's own installer writes `program`. Gives what the person hears at the end.
async fn finish_install(host: &TestHost, program: &Path) -> Option<String> {
    file(program);
    let done = ProviderInstallState {
        phase: ProviderInstallPhase::Succeeded,
        executable_path: Some(Some(program.display().to_string())),
        ..installing()
    };
    host.fake.install_updates().unwrap().send(done).unwrap();
    let ended =
        || codex_install(host).filter(|state| state.phase == ProviderInstallPhase::Succeeded);
    until("the end of the install", || ended().is_some()).await;
    ended().unwrap().message
}

fn installing() -> ProviderInstallState {
    ProviderInstallState {
        driver: "codex".into(),
        operation_id: Some("op".into()),
        phase: ProviderInstallPhase::Downloading,
        downloaded_bytes: 0,
        total_bytes: None,
        version: None,
        installed_version: None,
        executable_path: None,
        source: None,
        can_remove: false,
        message: None,
    }
}

const INSTALL: &str = "provider_install_start";

#[test]
fn only_the_persons_own_device_changes_programs() {
    let Some(home) = std::env::var_os(MARK).map(PathBuf::from) else {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        return run_in(&home, "only_the_persons_own_device_changes_programs");
    };
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        // As in the host.
        .thread_stack_size(8 << 20)
        .enable_all()
        .build()
        .unwrap()
        .block_on(callers(&home));
}

async fn callers(home: &Path) {
    let mesh = Mesh::new().await;
    let (a, b) = (&mesh.a, &mesh.b);
    let token = [("authorization", "Bearer ui-token")];
    let proxied = [token[0], ("x-forwarded-for", "100.64.0.2")];
    let mut window = socket("window", &format!("{}?token=ui-token", mesh.url), &[]).await;
    // The handshake of goat2_host_cli::cli::client::HostClient.
    let mut command_line = socket("command line", &mesh.url, &token).await;
    let mut browser = socket("browser", &mesh.url, &proxied).await;
    let mut phone = phone(a).await;
    let own = |name: &str| {
        let program = home.join("own").join(name);
        file(&program);
        program
    };
    let program = |path: &Path| change("codex-2", json!({"binaryPath": path}));

    // Without a fence everybody but the phone changes programs, as before.
    for caller in [&mut window, &mut command_line, &mut browser] {
        let first = own(caller.name);
        allowed(&caller.ask(program(&first)).await);
    }
    allowed(&window.ask(on_b(program(&own("b-first")))).await);
    let phone_before = phone.ask(program(&own("phone"))).await;
    assert_eq!(reason(&phone_before), "not_authorized", "{phone_before}");

    let fence = turn_on(home, a);
    let starts = |path: &Path| fence.unfenced_start(path, &[], None).is_ok();

    // A program.
    let (before_a, before_b) = (saved(a), saved(b));
    refused(&browser.ask(program(&own("by-browser"))).await);
    refused(&window.ask(on_b(program(&own("by-linked")))).await);
    let phone_now = phone.ask(program(&own("by-phone"))).await;
    assert_eq!(phone_now["error"], phone_before["error"]);
    assert_eq!((saved(a), saved(b)), (before_a, before_b));
    for caller in [&mut window, &mut command_line] {
        let new = own(&format!("{}-new", caller.name));
        assert!(!starts(&new));
        let answer = caller.ask(program(&new)).await;
        assert_eq!(allowed(&answer).get("providerNotice"), None, "{answer}");
        assert!(starts(&new), "it counts at once for the {}", caller.name);
    }

    // Something harmless.
    let mut named = change("codex-2", json!({"codeMode": "off"}));
    named["displayName"] = json!("Work");
    for caller in [&mut window, &mut command_line, &mut browser] {
        allowed(&caller.ask(named.clone()).await);
    }
    allowed(&window.ask(on_b(named.clone())).await);
    allowed(&window.ask(on_b(change("codex-3", json!({})))).await);
    assert_eq!(reason(&phone.ask(named).await), "not_authorized");

    // The answer says why a new value does not count, and the account works again once the person repaired it.
    let loads = |folder: Option<&str>| {
        let mut frame = change("codex-2", json!({}));
        frame["environment"] = json!([{"name": "NODE_PATH", "value": folder}]);
        frame
    };
    refused(&browser.ask(loads(Some("/own/modules"))).await);
    let answer = window.ask(loads(Some("/own/modules"))).await;
    let note = allowed(&answer)["providerNotice"].as_str().unwrap();
    let is_told = note.contains("is saved") && note.contains("NODE_PATH");
    assert!(is_told && !note.contains("/own/"), "{note}");
    assert!(fence.account_refusal("codex-2").is_some());
    let answer = window.ask(loads(None)).await;
    assert_eq!(allowed(&answer).get("providerNotice"), None, "{answer}");
    assert_eq!(fence.account_refusal("codex-2"), None);

    // Codex hooks.
    let hooks = json!({"type": "codex_hooks", "request": {"op": "update", "updates": [
        {"hookId": "codex_hook_0123456789abcdef0123456789abcdef", "enabled": true},
    ]}});
    refused(&browser.ask(hooks.clone()).await);
    refused(&window.ask(on_b(hooks.clone())).await);
    // The fake Codex knows none, so it is asked and has nothing to change.
    assert_ne!(window.ask(hooks).await["error"]["reason"], "not_allowed");
    let list = json!({"type": "codex_hooks", "request": {"op": "list"}});
    for answer in [
        browser.ask(list.clone()).await,
        window.ask(on_b(list)).await,
    ] {
        assert_ne!(answer["error"]["reason"], "not_allowed", "{answer}");
    }
    // Signing out stays open to a linked machine. The fake has no sign-in.
    let sign_out = json!({"type": "provider_auth_logout", "instanceId": "codex"});
    let answer = window.ask(on_b(sign_out)).await;
    assert_ne!(answer["error"]["reason"], "not_allowed", "{answer}");

    installs(
        &mesh,
        &fence,
        &mut window,
        &mut command_line,
        &mut browser,
        home,
    )
    .await;
    let install = json!({"type": INSTALL, "instanceId": "codex"});
    assert_eq!(reason(&phone.ask(install).await), "not_authorized");

    // An account that is there for the person alone is removed by the person.
    let remove = json!({"type": "delete_provider_instance", "instanceId": "codex-2"});
    allowed(&window.ask(remove.clone()).await);
    allowed(&window.ask(on_b(remove)).await);

    // Off again.
    vault_fence::clear();
    allowed(&browser.ask(program(&own("by-browser"))).await);
    allowed(&window.ask(on_b(program(&own("by-linked")))).await);
    mesh.close().await;
}

async fn installs(
    mesh: &Mesh,
    fence: &Arc<VaultFence>,
    window: &mut Caller,
    command_line: &mut Caller,
    browser: &mut Caller,
    home: &Path,
) {
    let (a, b) = (&mesh.a, &mesh.b);
    for host in [a, b] {
        host.fake.set_provider_setup(None, Some(installing()));
    }
    let install = json!({"type": INSTALL, "instanceId": "codex"});
    let session = || {
        fence.for_session(&SessionInput {
            thread: "t1",
            mode: &goat2_contracts::RuntimeModeKnown::FullAccess.into(),
            support: VaultFenceSupport::Supported,
            program: None,
            arguments: &[],
            provider_homes: &[],
            workspaces: &[],
            delivered: &[],
        })
    };
    let by_name = |name: &str| fence.unfenced_start(Path::new(name), &[], None).is_ok();

    // Not while an agent runs, whoever asks.
    let running = session();
    assert!(
        matches!(running, SessionFence::Request { .. }),
        "{running:?}"
    );
    let answer = window.ask(install.clone()).await;
    assert_eq!(reason(&answer), "not_allowed", "{answer}");
    let text = answer["error"]["message"].as_str().unwrap();
    assert!(text.contains("still running"), "{answer}");
    drop(running);

    let turns = [(window, true), (command_line, true), (browser, false)];
    for (n, (caller, counts)) in turns.into_iter().enumerate() {
        allowed(&caller.ask(install.clone()).await);
        let held = session();
        assert!(matches!(held, SessionFence::Refuse(_)), "{held:?}");
        let name = format!("native-{n}");
        let told = finish_install(a, &home.join("vendor").join(&name)).await;
        assert_eq!(told.is_none(), counts, "{}: {told:?}", caller.name);
        assert_eq!(by_name(&name), counts, "{}", caller.name);
        if let Some(told) = told {
            assert!(told.contains("off and on again"), "{told}");
        }
        let after = session();
        assert!(matches!(after, SessionFence::Request { .. }), "{after:?}");
        drop(after);
        if counts {
            // Later on: the window starts the install for the other machine.
            allowed(&caller.ask(on_b(install.clone())).await);
            let told = finish_install(b, &home.join("vendor").join(format!("b-{n}"))).await;
            assert!(told.unwrap().contains("off and on again"));
            assert!(!by_name(&format!("b-{n}")));
        }
    }
}
