//! goat2 provider commands against a scripted host, for what a real scratch host cannot show: two machines of one
//! name, an older GOAT, machines that do not answer, and refused arguments. Every case is a whole command line, run
//! as the binary runs it. The commands against real hosts are in goat2-host/tests/provider_accounts_cli.rs.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::routing::get;
use goat2_contracts::{HostFrame, HostSettings};
use serde_json::{Value, json};

use crate::cli::{CliOutput, args, run_args};

const HERE: &str = "device-here";
const STUDIO: &str = "device-studio";

/// One machine as the scripted host shows it.
#[derive(Clone)]
struct Machine {
    providers: Vec<Value>,
    settings: Value,
    /// The machine answers every request with this code and message.
    fails: Option<(&'static str, &'static str)>,
    /// The machine keeps no account settings, as a GOAT from before them: it answers ok and drops them.
    drops_policy: bool,
    /// The machine never answers.
    silent: bool,
    /// Optional auth state returned by `provider_auth_start`.
    auth_start_state: Option<Value>,
}

impl Default for Machine {
    fn default() -> Self {
        Self {
            providers: vec![
                account("codex", "codex", None),
                account("codex-2", "codex", Some("Work")),
                account("claudeAgent", "claudeAgent", None),
            ],
            settings: json!({}),
            fails: None,
            drops_policy: false,
            silent: false,
            auth_start_state: None,
        }
    }
}

struct Script {
    /// What host_status says beyond its required fields.
    flags: Value,
    fleet: Vec<(&'static str, &'static str)>,
    /// By node id; this machine's own is the empty string.
    machines: Mutex<BTreeMap<&'static str, Machine>>,
    seen: Mutex<Vec<Value>>,
    data_dir: std::path::PathBuf,
}

struct FakeHost {
    script: Arc<Script>,
    _dir: tempfile::TempDir,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for FakeHost {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn account(id: &str, driver: &str, alias: Option<&str>) -> Value {
    let mut row = json!({
        "instanceId": id, "driver": driver, "enabled": true,
        "capabilities": goat2_host_engines::engine::codex::codex_capabilities(),
        "probe": {
            "installed": true, "version": "1.0.0", "status": "ready", "auth": {"status": "authenticated"},
            "models": [], "checkedAt": "2026-12-23T00:00:00Z",
        },
    });
    if let Some(alias) = alias {
        row["displayName"] = alias.into();
    }
    row
}

fn new_host_flags() -> Value {
    json!({"remoteSettings": true, "remoteProviderFlows": true, "multiAccountSettings": true})
}

async fn fake_host(
    flags: Value,
    fleet: &[(&'static str, &'static str)],
    machines: impl IntoIterator<Item = (&'static str, Machine)>,
) -> FakeHost {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = std::fs::canonicalize(dir.path()).unwrap();
    let script = Arc::new(Script {
        flags,
        fleet: fleet.to_vec(),
        machines: Mutex::new(machines.into_iter().collect()),
        seen: Mutex::default(),
        data_dir: data_dir.clone(),
    });
    let app = axum::Router::new()
        .route("/health", get(health))
        .route("/ws", get(socket))
        .with_state(script.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let host_json = data_dir.join("host.json");
    std::fs::write(
        &host_json,
        json!({
            "pid": std::process::id(), "pgid": 0, "port": port, "generation": 1, "token": "scripted-host-token",
            "instance": "scripted", "dataDir": data_dir,
        })
        .to_string(),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&host_json, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    FakeHost {
        script,
        _dir: dir,
        server,
    }
}

async fn health(State(script): State<Arc<Script>>) -> axum::Json<Value> {
    axum::Json(json!({
        "instance": "scripted", "pid": std::process::id(), "dataDir": script.data_dir,
    }))
}

async fn socket(
    State(script): State<Arc<Script>>,
    upgrade: WebSocketUpgrade,
) -> axum::response::Response {
    upgrade.on_upgrade(move |mut ws| async move {
        let mut ws_sub_id: Option<String> = None;
        while let Some(Ok(message)) = ws.recv().await {
            let Message::Text(text) = message else {
                continue;
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["type"] == "subscribe_providers" {
                ws_sub_id = frame["subId"].as_str().map(str::to_owned);
            }
            script.seen.lock().unwrap().push(frame.clone());
            if let Some(answer) = script.answer(&frame) {
                // The script says what a host can say: a frame that is not one is a broken test.
                serde_json::from_value::<HostFrame>(answer.clone())
                    .unwrap_or_else(|why| panic!("{why}: {answer}"));
                if ws.send(Message::text(answer.to_string())).await.is_err() {
                    return;
                }
                // Mirror a real host pushing the updated providers snapshot after an auth response.
                if frame["type"] == "provider_auth_respond"
                    && let Some(sub_id) = ws_sub_id.as_deref()
                {
                    let providers = script
                        .machines
                        .lock()
                        .unwrap()
                        .get(frame["machine"]["nodeId"].as_str().unwrap_or(""))
                        .map(|m| m.providers.clone())
                        .unwrap_or_default();
                    let push = json!({
                        "type": "providers",
                        "subId": sub_id,
                        "providers": providers,
                    });
                    if ws.send(Message::text(push.to_string())).await.is_err() {
                        return;
                    }
                }
            }
        }
    })
}

impl Script {
    fn answer(&self, frame: &Value) -> Option<Value> {
        let kind = frame["type"].as_str().unwrap();
        let (sub, req) = (&frame["subId"], &frame["reqId"]);
        match kind {
            "unsubscribe" | "pong" => return None,
            "subscribe_host_status" => {
                let mut status = json!({
                    "type": "host_status", "subId": sub,
                    "pressure": {"level": "ok", "since": "2026-12-23T00:00:00Z", "reasons": [], "loadPerCore": 0.1,
                        "eventLoopDelayMs": null},
                    "disk": {"level": "ok", "since": "2026-12-23T00:00:00Z", "availableBytes": 1, "totalBytes": 2},
                    "admission": {"running": 0, "waiting": 0, "waitingThreadIds": [], "maxRuns": null},
                });
                for (flag, on) in self.flags.as_object().unwrap() {
                    status[flag] = on.clone();
                }
                return Some(status);
            }
            "subscribe_fleet" => {
                let machines: Vec<Value> = self
                    .fleet
                    .iter()
                    .map(|(id, name)| {
                        json!({"status": {"machine": {"nodeId": id, "name": name}, "state": "online"}})
                    })
                    .collect();
                return Some(
                    json!({"type": "fleet", "subId": sub, "snapshot": {"machines": machines}}),
                );
            }
            _ => {}
        }
        let mut machines = self.machines.lock().unwrap();
        let machine = machines
            .get_mut(frame["machine"]["nodeId"].as_str().unwrap_or(""))
            .expect("a machine of the script");
        if machine.silent {
            return None;
        }
        if let Some((code, message)) = machine.fails {
            return Some(if sub.is_null() {
                json!({"type": "command_result", "reqId": req, "ok": false, "error": {
                    "code": "failed_precondition", "reason": code, "message": message, "retryable": false}})
            } else {
                json!({"type": "error", "subId": sub, "code": code, "message": message})
            });
        }
        match kind {
            "subscribe_providers" => {
                Some(json!({"type": "providers", "subId": sub, "providers": machine.providers}))
            }
            "subscribe_settings" => {
                let mut settings = serde_json::to_value(HostSettings::default()).unwrap();
                for (key, value) in machine.settings.as_object().unwrap() {
                    settings[key] = value.clone();
                }
                Some(json!({"type": "settings", "subId": sub, "settings": settings}))
            }
            "update_settings" => {
                for (key, value) in frame.as_object().unwrap() {
                    if !machine.drops_policy
                        && !["type", "reqId", "clientRequestId", "machine"].contains(&key.as_str())
                    {
                        machine.settings[key] = value.clone();
                    }
                }
                Some(json!({"type": "command_result", "reqId": req, "ok": true}))
            }
            "set_provider_instance" => {
                if machine.auth_start_state.is_some()
                    && let (Some(id), Some(driver)) =
                        (frame["instanceId"].as_str(), frame["driver"].as_str())
                    && !machine
                        .providers
                        .iter()
                        .any(|p| p["instanceId"].as_str() == Some(id))
                {
                    machine
                        .providers
                        .push(account(id, driver, frame["displayName"].as_str()));
                }
                Some(json!({"type": "command_result", "reqId": req, "ok": true}))
            }
            "provider_auth_start" => {
                if let Some(state) = machine.auth_start_state.clone() {
                    if let Some(id) = frame["instanceId"].as_str()
                        && let Some(row) = machine
                            .providers
                            .iter_mut()
                            .find(|p| p["instanceId"].as_str() == Some(id))
                    {
                        row["authFlow"] = state.clone();
                    }
                    Some(json!({
                        "type": "command_result",
                        "reqId": req,
                        "ok": true,
                        "value": {
                            "authState": state,
                            "authFlowCreated": true,
                        }
                    }))
                } else {
                    Some(json!({"type": "command_result", "reqId": req, "ok": true}))
                }
            }
            "provider_auth_respond" => {
                let id = frame["instanceId"].as_str().unwrap_or("");
                let flow_id = frame["flowId"].as_str().unwrap_or("");
                let done = json!({
                    "instanceId": id,
                    "phase": "succeeded",
                    "flowId": flow_id,
                    "authorizationUrl": null,
                    "expiresAt": null,
                    "message": null,
                });
                if let Some(row) = machine
                    .providers
                    .iter_mut()
                    .find(|p| p["instanceId"].as_str() == Some(id))
                {
                    row["authFlow"] = done.clone();
                }
                Some(json!({
                    "type": "command_result",
                    "reqId": req,
                    "ok": true,
                    "value": { "authState": done }
                }))
            }
            "provider_auth_cancel" => {
                let id = frame["instanceId"].as_str().unwrap_or("");
                let flow_id = frame["flowId"].as_str().unwrap_or("");
                let cancelled = json!({
                    "instanceId": id,
                    "phase": "cancelled",
                    "flowId": flow_id,
                    "authorizationUrl": null,
                    "expiresAt": null,
                    "message": "The sign-in was cancelled.",
                });
                if let Some(row) = machine
                    .providers
                    .iter_mut()
                    .find(|p| p["instanceId"].as_str() == Some(id))
                {
                    row["authFlow"] = cancelled.clone();
                }
                Some(json!({
                    "type": "command_result",
                    "reqId": req,
                    "ok": true,
                    "value": { "authState": cancelled }
                }))
            }
            _ => Some(json!({"type": "command_result", "reqId": req, "ok": true})),
        }
    }
}

impl FakeHost {
    async fn run(&self, args: &[&str]) -> CliOutput {
        let mut argv: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        argv.push("--data-dir".to_owned());
        argv.push(self.script.data_dir.to_string_lossy().into_owned());
        run_args(argv).await
    }
    async fn json(&self, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        let out = self.run(&args).await;
        let mut answer: Value = serde_json::from_str(&out.stdout)
            .unwrap_or_else(|why| panic!("{why}: {} {}", out.stdout, out.stderr));
        answer["exit"] = out.exit_code.into();
        answer
    }
    /// The frames of one type the command sent.
    fn sent(&self, kind: &str) -> Vec<Value> {
        let seen = self.script.seen.lock().unwrap();
        seen.iter().filter(|f| f["type"] == kind).cloned().collect()
    }
    /// Frames that would change something.
    fn changes(&self) -> Vec<Value> {
        let seen = self.script.seen.lock().unwrap();
        let reads =
            |kind: &str| kind.starts_with("subscribe") || kind == "unsubscribe" || kind == "pong";
        seen.iter()
            .filter(|f| !reads(f["type"].as_str().unwrap()))
            .cloned()
            .collect()
    }
}

fn message(answer: &Value) -> &str {
    answer["message"].as_str().unwrap_or_default()
}

/// Every command that changes an account or a policy, without a host option.
const CHANGES: [&[&str]; 9] = [
    &["provider", "use", "codex", "codex-2", "--move-threads"],
    &["provider", "pause", "codex:work", "--on"],
    &["provider", "rename", "codex:WORK", "Client"],
    &["provider", "order", "codex", "codex-2,codex"],
    &["provider", "policy", "--auto-switch", "on"],
    &["provider", "add", "codex", "--alias", "New"],
    &["provider", "logout", "codex-2"],
    &["provider", "remove", "codex-2", "--yes"],
    &["provider", "login", "codex-2"],
];

#[test]
fn every_command_takes_a_host_in_both_spellings_and_refuses_what_it_does_not_know() {
    let mut commands: Vec<&[&str]> = CHANGES.to_vec();
    commands.push(&["provider", "list"]);
    commands.push(&["provider", "policy"]);
    for command in &commands {
        for host in [
            &["--host", "Mac Studio"][..],
            &["--machine", "Mac Studio"],
            &["--host=local"],
            &["--machine=device-1"],
        ] {
            let argv = [*command, host].concat();
            args::parse(argv.clone()).unwrap_or_else(|why| panic!("{argv:?}: {}", why.message));
        }
        for bad in [
            &["--host"][..],
            &["--host="],
            &["--host", "a", "--machine", "b"],
            &["--api-key", "sk-typed-on-the-command-line"],
            &["--password=typed-on-the-command-line"],
        ] {
            let argv = [*command, bad].concat();
            let refused = args::parse(argv.clone()).expect_err(&format!("{argv:?}"));
            assert_eq!(refused.code, "invalid_arguments", "{argv:?}");
            assert!(!refused.message.contains("typed-on-the-command-line"));
        }
    }
    for bad in [
        &["provider", "list", "--all-hosts", "--host", "a"][..],
        &["provider", "add"],
        &["provider", "add", "--alias", "Work"],
        &["provider", "add", "codex", "--alias", "  "],
        &["provider", "login"],
        &["provider", "login", "codex", "--handoff", "phone"],
        &["provider", "login", "codex", "sk-typed-on-the-command-line"],
        &["provider", "use", "codex"],
        &["provider", "pause", "codex"],
        &["provider", "pause", "codex", "--on", "--off"],
        &["provider", "rename", "codex"],
        &["provider", "rename", "codex", ""],
        &["provider", "order", "codex"],
        &["provider", "order", "codex", "codex,,codex-2"],
        &["provider", "remove"],
        &["provider", "policy", "--auto-switch", "maybe"],
        &["provider", "policy", "--session-switch", "later"],
        &["provider", "policy", "extra"],
    ] {
        let refused = args::parse(bad.iter().copied()).expect_err(&format!("{bad:?}"));
        assert_eq!(refused.code, "invalid_arguments", "{bad:?}");
        assert!(!refused.message.contains("typed-on-the-command-line"));
    }
}

#[tokio::test]
async fn each_command_explains_itself_and_the_general_help_lists_it() {
    let help = |words: &[&str]| {
        let argv = [words, &["--help"]].concat();
        run_args(argv.into_iter().map(str::to_owned).collect())
    };
    let general = help(&[]).await.stdout;
    let provider = help(&["provider"]).await.stdout;
    for command in [
        "list", "add", "login", "logout", "use", "pause", "rename", "order", "remove", "policy",
        "enable", "disable", "update", "default", "check",
    ] {
        let line = format!("provider {command}");
        assert!(general.contains(&line), "{command}");
        assert!(provider.contains(&line), "{command}");
        let own = help(&["provider", command]).await;
        assert_eq!(own.exit_code, 0);
        assert!(
            own.stdout.contains(&format!("goat2 {line}")),
            "{}",
            own.stdout
        );
        assert!(
            own.stdout.lines().count() < 30,
            "{command} shows its own help"
        );
    }
    let policy = help(&["provider", "policy"]).await.stdout;
    assert!(
        policy.contains("restart (the default): they move"),
        "{policy}"
    );
    assert!(policy.contains("Claude usage"), "{policy}");
}

#[tokio::test]
async fn a_host_is_local_then_a_node_id_then_a_name_in_any_letter_case() {
    let fleet = [
        (HERE, "Laptop"),
        (STUDIO, "Mac Studio"),
        ("device-1", "device-studio"),
        ("device-2", "Build"),
        ("device-3", "build"),
    ];
    let machines = [
        ("", Machine::default()),
        (STUDIO, Machine::default()),
        ("device-1", Machine::default()),
    ];
    let host = fake_host(new_host_flags(), &fleet, machines).await;
    let targets = async |name: &str| {
        host.script.seen.lock().unwrap().clear();
        let answer = host.json(&["provider", "list", "--host", name]).await;
        let asked = host.sent("subscribe_providers");
        (answer, asked.first().map(|f| f["machine"].clone()))
    };
    let (answer, asked) = targets("local").await;
    assert_eq!(
        (answer["exit"].clone(), asked),
        (json!(0), Some(Value::Null))
    );
    // This machine by its own name is this machine: nothing is relayed.
    assert_eq!(targets("LAPTOP").await.1, Some(Value::Null));
    let studio = json!({"nodeId": STUDIO, "name": "Mac Studio"});
    let (answer, asked) = targets("mac studio").await;
    assert_eq!(asked.as_ref(), Some(&studio));
    assert_eq!(answer["machine"], studio);
    // An exact node id wins over a machine that carries it as its name.
    assert_eq!(targets(STUDIO).await.1, Some(studio));

    let (answer, asked) = targets("BUILD").await;
    assert_eq!((answer["exit"].as_i64(), asked), (Some(1), None));
    assert_eq!(answer["code"], "ambiguous_host", "{answer}");
    for candidate in ["device-2", "device-3"] {
        assert!(message(&answer).contains(candidate), "{answer}");
    }
    assert!(!message(&answer).contains(STUDIO), "{answer}");
    let (answer, _) = targets("nowhere").await;
    assert_eq!(answer["code"], "machine_not_found", "{answer}");
}

#[tokio::test]
async fn an_account_is_an_exact_id_then_driver_and_alias_and_two_matches_are_refused() {
    let machine = Machine {
        providers: vec![
            account("codex", "codex", None),
            account("codex-2", "codex", Some("Work")),
            account("codex-3", "codex", Some("WORK")),
            account("claude-2", "claudeAgent", Some("Work")),
        ],
        ..Machine::default()
    };
    let host = fake_host(new_host_flags(), &[(HERE, "Laptop")], [("", machine)]).await;
    let paused = async |name: &str| {
        host.script.seen.lock().unwrap().clear();
        let answer = host.json(&["provider", "pause", name, "--on"]).await;
        let edits = host.sent("patch_provider_accounts");
        (
            answer,
            edits.first().map(|f| f["edit"]["instanceId"].clone()),
        )
    };
    assert_eq!(paused("codex-3").await.1, Some(json!("codex-3")));
    assert_eq!(paused("CLAUDEagent:wORK").await.1, Some(json!("claude-2")));
    let (answer, edited) = paused("codex:work").await;
    assert_eq!(
        (answer["code"].clone(), edited),
        (json!("ambiguous_account"), None)
    );
    for candidate in ["codex-2", "codex-3"] {
        assert!(message(&answer).contains(candidate), "{answer}");
    }
    assert!(!message(&answer).contains("claude-2"), "{answer}");
    let (answer, _) = paused("codex:Home").await;
    assert_eq!(answer["code"], "provider_not_found", "{answer}");
    // use looks inside the driver it names.
    let answer = host.json(&["provider", "use", "codex", "claude-2"]).await;
    assert_eq!(answer["exit"], 1);
    assert!(message(&answer).contains("claudeAgent"), "{answer}");
    let answer = host.json(&["provider", "use", "codex", "work"]).await;
    assert_eq!(answer["code"], "ambiguous_account", "{answer}");
}

#[tokio::test]
async fn an_account_is_added_without_a_name_in_the_next_free_slot() {
    let mut second = account("CODEX-2", "codex", None);
    second["accountName"] = "j•••@example.com".into();
    let machine = Machine {
        providers: vec![account("codex", "codex", None), second],
        // A removed account the settings still name keeps its id.
        settings: json!({"pausedAccounts": {"codex": ["codex-3"]}}),
        ..Machine::default()
    };
    let host = fake_host(new_host_flags(), &[(HERE, "Laptop")], [("", machine)]).await;
    let answer = host.json(&["provider", "add", "codex"]).await;
    assert_eq!(answer["exit"], 0, "{answer}");
    assert_eq!(
        answer["account"],
        json!({"instanceId": "codex-4", "driver": "codex", "alias": null})
    );
    let sent = host.sent("set_provider_instance");
    assert_eq!(sent[0]["instanceId"], "codex-4");
    assert!(sent[0].get("displayName").is_none(), "{}", sent[0]);
    let said = host.run(&["provider", "add", "codex"]).await.stdout;
    assert!(said.contains("Added codex-4. Sign it in with"), "{said}");

    // An account without an alias goes by the name of its sign-in, in the list and as an argument.
    let rows = host.json(&["provider", "list"]).await["providers"].clone();
    assert_eq!(
        (&rows[1]["alias"], &rows[1]["accountName"]),
        (&Value::Null, &json!("j•••@example.com"))
    );
    let people = host.run(&["provider", "list"]).await.stdout;
    assert!(
        people.contains("NAME") && people.contains("j•••@example.com"),
        "{people}"
    );
    host.json(&["provider", "pause", "codex:J•••@example.com", "--on"])
        .await;
    let edits = host.sent("patch_provider_accounts");
    assert_eq!(edits[0]["edit"]["instanceId"], "CODEX-2", "{edits:?}");
}

/// An older host does not know the account edit, and takes frames for other machines as its own when it does not
/// relay them either.
#[tokio::test]
async fn an_older_host_is_named_and_nothing_is_sent_to_it() {
    let fleet = [(HERE, "Laptop"), (STUDIO, "Mac Studio")];
    let machines = [("", Machine::default()), (STUDIO, Machine::default())];
    let relays = json!({"remoteSettings": true, "remoteProviderFlows": true});
    let host = fake_host(relays, &fleet, machines.clone()).await;
    for command in &CHANGES[..5] {
        for target in ["local", "Mac Studio"] {
            let argv = [*command, &["--host", target]].concat();
            let answer = host.json(&argv).await;
            assert_eq!(answer["exit"], 1, "{argv:?}");
            assert_eq!(answer["code"], "host_outdated", "{argv:?} {answer}");
            assert!(message(&answer).contains("Update GOAT"), "{answer}");
        }
    }
    assert_eq!(host.changes(), Vec::<Value>::new());
    assert_eq!(host.json(&["provider", "list"]).await["exit"], 0);

    let older = fake_host(json!({}), &fleet, machines).await;
    for command in CHANGES.iter().chain([&["provider", "list"][..]].iter()) {
        let argv = [*command, &["--host", "Mac Studio"]].concat();
        let answer = older.json(&argv).await;
        assert_eq!(answer["code"], "host_outdated", "{argv:?} {answer}");
    }
    assert_eq!(older.changes(), Vec::<Value>::new());
    assert_eq!(older.sent("subscribe_providers"), Vec::<Value>::new());
}

/// This host relays, the machine it relays to is older: that machine takes the settings frame and drops what it does
/// not know, so an answer of ok alone would claim a change that never happened.
#[tokio::test]
async fn a_policy_another_machine_did_not_keep_is_an_error() {
    let studio = Machine {
        drops_policy: true,
        ..Machine::default()
    };
    let host = fake_host(
        new_host_flags(),
        &[(HERE, "Laptop"), (STUDIO, "Mac Studio")],
        [("", Machine::default()), (STUDIO, studio)],
    )
    .await;
    let set = ["provider", "policy", "--codex-credits", "on"];
    let kept = host.json(&set).await;
    assert_eq!(
        (kept["exit"].as_i64(), &kept["policy"]["codexCredits"]),
        (Some(0), &json!(true))
    );
    let dropped = host
        .json(&[&set[..], &["--host", "Mac Studio"]].concat())
        .await;
    assert_eq!(dropped["exit"], 1, "{dropped}");
    assert_eq!(dropped["code"], "remote_outdated", "{dropped}");
    assert!(message(&dropped).contains("Mac Studio"), "{dropped}");
}

#[tokio::test]
async fn all_hosts_shows_a_row_for_every_machine_and_the_reason_when_one_does_not_answer() {
    let failing = |code, message| Machine {
        fails: Some((code, message)),
        ..Machine::default()
    };
    let host = fake_host(
        new_host_flags(),
        &[
            (HERE, "Laptop"),
            (STUDIO, "Mac Studio"),
            ("device-old", "Old"),
            ("device-off", "Off"),
        ],
        [
            ("", Machine::default()),
            (STUDIO, Machine::default()),
            (
                "device-old",
                failing("remote_outdated", "Old runs an older GOAT 2"),
            ),
            (
                "device-off",
                failing("remote_unreachable", "Off is offline or unreachable"),
            ),
        ],
    )
    .await;
    let answer = host.json(&["provider", "list", "--all-hosts"]).await;
    assert_eq!(answer["exit"], 0, "{answer}");
    let rows = answer["hosts"].as_array().unwrap();
    let shown: Vec<_> = rows
        .iter()
        .map(|row| {
            (
                row["machine"]["name"].as_str().unwrap(),
                row["status"].as_str().unwrap(),
                row["reason"].as_str(),
                row["providers"].as_array().unwrap().len(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("Laptop", "ok", None, 3),
            ("Mac Studio", "ok", None, 3),
            ("Old", "error", Some("remote_outdated"), 0),
            ("Off", "error", Some("remote_unreachable"), 0),
        ]
    );
    let people = host.run(&["provider", "list", "--all-hosts"]).await.stdout;
    for text in [
        "Laptop (this machine)",
        "Mac Studio",
        "Off is offline or unreachable",
    ] {
        assert!(people.contains(text), "{people}");
    }
}

/// A machine that accepts the request and never answers costs its own bounded wait and no other row.
#[tokio::test]
async fn all_hosts_waits_a_bounded_time_for_a_silent_machine() {
    let silent = Machine {
        silent: true,
        ..Machine::default()
    };
    let host = fake_host(
        new_host_flags(),
        &[(HERE, "Laptop"), (STUDIO, "Mac Studio")],
        [("", Machine::default()), (STUDIO, silent)],
    )
    .await;
    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        host.json(&["provider", "list", "--all-hosts"]),
    )
    .await
    .expect("a silent machine held the list up");
    assert_eq!(answer["hosts"][0]["status"], "ok", "{answer}");
    assert_eq!(answer["hosts"][1]["reason"], "timeout", "{answer}");
}

#[tokio::test]
async fn a_row_says_why_and_until_when_an_account_is_closed_and_what_is_left() {
    let mut open = account("codex", "codex", Some("Personal"));
    open["usage"] = json!({
        "providerInstanceId": "codex", "checkedAt": "2026-12-23T00:00:00Z",
        "windows": [
            {"id": "seven_day_opus", "kind": "weekly", "label": "Weekly Opus", "modelIds": ["opus"], "usedPercent": 90.0},
            {"id": "primary", "kind": "session", "label": "Session", "usedPercent": 41.6,
                "resetsAt": "2026-12-23T05:00:00Z"},
            {"id": "secondary", "kind": "weekly", "label": "Weekly", "usedPercent": 7.0},
        ],
        "credits": {"hasCredits": true, "unlimited": false, "balance": "12.50"},
    });
    let mut limited = account("codex-2", "codex", Some("Work"));
    limited["accountHealth"] = json!({
        "status": "cooldown", "closedReason": "quota_exhausted", "cooldownUntil": "2026-12-23T09:30:00Z",
        "cooldownBucket": "five_hour",
    });
    let mut paused = account("codex-3", "codex", None);
    paused["accountHealth"] = json!({"status": "closed", "closedReason": "paused"});
    let mut out = account("claudeAgent", "claudeAgent", None);
    out["probe"]["auth"]["status"] = "unauthenticated".into();
    let mut off = account("claude-2", "claudeAgent", None);
    off["enabled"] = false.into();
    let mut both = account("cursor", "cursor", None);
    both["accountHealth"] = json!({"status": "closed", "closedReason": "signed_out"});
    let machine = Machine {
        providers: vec![open, limited, paused, out, off, both],
        settings: json!({
            "driverDefaultAccounts": {"codex": "codex-2"}, "pausedAccounts": {"codex": ["codex-3"], "cursor": ["cursor"]},
        }),
        ..Machine::default()
    };
    let host = fake_host(new_host_flags(), &[(HERE, "Laptop")], [("", machine)]).await;
    let answer = host.json(&["provider", "list"]).await;
    let rows = answer["providers"].as_array().unwrap();
    let column = |key: &str| rows.iter().map(|r| r[key].clone()).collect::<Vec<_>>();
    assert_eq!(column("slot"), [1, 2, 3, 1, 2, 1]);
    assert_eq!(column("isDefault"), [false, true, false, true, false, true]);
    assert_eq!(column("paused"), [false, false, true, false, false, true]);
    assert_eq!(rows[0]["alias"], "Personal");
    assert_eq!(rows[2]["alias"], Value::Null);
    assert_eq!(rows[0]["account"], json!({"status": "open"}));
    assert_eq!(
        rows[1]["account"],
        json!({"status": "cooldown", "reason": "quota_exhausted", "until": "2026-12-23T09:30:00Z",
            "limit": "five_hour"})
    );
    assert_eq!(
        rows[2]["account"],
        json!({"status": "closed", "reason": "paused"})
    );
    assert_eq!(
        rows[3]["account"],
        json!({"status": "closed", "reason": "signed_out"})
    );
    assert_eq!(rows[4]["account"], json!({"status": "off"}));
    // The limits of the whole account, never the one of a single model.
    assert_eq!(
        rows[0]["usage"]["fiveHour"],
        json!({"usedPercent": 41.6, "resetsAt": "2026-12-23T05:00:00Z"})
    );
    assert_eq!(rows[0]["usage"]["weekly"], json!({"usedPercent": 7.0}));
    assert_eq!(
        rows[0]["credits"],
        json!({"hasCredits": true, "unlimited": false, "balance": "12.50"})
    );
    assert_eq!(rows[1]["usage"], Value::Null);
    // What the command printed before stays.
    for key in [
        "instanceId",
        "driver",
        "enabled",
        "displayName",
        "state",
        "authStatus",
        "modelCount",
    ] {
        assert!(rows.iter().all(|r| r.get(key).is_some()), "{key}");
    }

    let people = host.run(&["provider", "list"]).await.stdout;
    let line = |id: &str| {
        let found = people
            .lines()
            .find(|l| l.split_whitespace().any(|w| w == id));
        found.unwrap_or_else(|| panic!("{id}: {people}"))
    };
    let until = chrono::DateTime::parse_from_rfc3339("2026-12-23T09:30:00Z")
        .unwrap()
        .with_timezone(&chrono::Local)
        .format("%Y-%m-%d %H:%M")
        .to_string();
    assert!(
        line("codex").contains("42%") && line("codex").contains("7%"),
        "{people}"
    );
    assert!(line("codex").contains("12.50"), "{people}");
    assert!(line("codex-2").contains("default"), "{people}");
    assert!(
        line("codex-2").contains("cooldown") && line("codex-2").contains(&until),
        "{people}"
    );
    assert!(line("codex-3").contains("paused"), "{people}");
    assert!(line("claudeAgent").contains("signed out"), "{people}");
    // Signing it in would not make it take work: both reasons show.
    assert!(
        line("cursor").contains("closed (signed out, paused)"),
        "{people}"
    );
}

#[test]
fn use_says_what_the_threads_of_the_other_accounts_do() {
    let command = args::ProviderCommand::Use {
        driver: "codex".into(),
        account: "codex-2".into(),
        move_threads: false,
        host: None,
    };
    let said = |threads: Value| {
        let mut value = json!({"driver": "codex", "defaultAccount": {"instanceId": "codex-2", "alias": "Work"}});
        value["threads"] = threads;
        crate::cli::output::provider::render_human(&value, &command).unwrap()
    };
    assert!(!said(Value::Null).contains("Threads"));
    assert!(said(json!({"count": 3, "moving": true})).contains("moving to it"));
    let stay = said(json!({"count": 3, "moving": false}));
    assert!(
        stay.contains("3") && stay.contains("--move-threads"),
        "{stay}"
    );
}

#[tokio::test]
async fn login_resume_flag_parses_and_shows_in_help() {
    let parsed_flow_only = args::parse(["provider", "login", "--resume", "flow-abc-123"])
        .expect("provider login --resume <flow_id> must parse");
    assert_eq!(
        parsed_flow_only.command,
        args::CliCommand::Provider(args::ProviderCommand::Login {
            account: None,
            resume: Some("flow-abc-123".into()),
            handoff: None,
            host: None,
        })
    );
    let parsed_with_account = args::parse([
        "provider",
        "login",
        "codex-2",
        "--resume=flow-abc-123",
        "--handoff",
        "browser",
        "--host",
        "Mac Studio",
    ])
    .expect("provider login <account> --resume <flow_id> must parse");
    assert_eq!(
        parsed_with_account.command,
        args::CliCommand::Provider(args::ProviderCommand::Login {
            account: Some("codex-2".into()),
            resume: Some("flow-abc-123".into()),
            handoff: Some(args::SignInHandoff::Browser),
            host: Some("Mac Studio".into()),
        })
    );
    for bad in [
        &["provider", "login", "--resume"][..],
        &["provider", "login", "--resume="],
        &["provider", "login", "--resume", "flow with space"],
        &[
            "provider", "login", "--resume", "flow-1", "--resume", "flow-2",
        ],
        &[
            "provider", "login", "codex-2", "extra", "--resume", "flow-1",
        ],
    ] {
        let err = args::parse(bad.iter().copied()).expect_err(&format!("{bad:?}"));
        assert_eq!(err.code, "invalid_arguments", "{bad:?}");
    }
    let help = run_args(vec!["provider".into(), "login".into(), "--help".into()]).await;
    assert_eq!(help.exit_code, 0);
    assert!(
        help.stdout.contains("--resume"),
        "provider login --help must document --resume: {}",
        help.stdout
    );
}

#[tokio::test]
async fn agent_thread_shell_preserves_flow_and_returns_needs_person_with_flow_id_and_origin() {
    let machine = Machine {
        auth_start_state: Some(json!({
            "instanceId": "codex-2",
            "phase": "waiting",
            "flowId": "flow-agent-42",
            "authorizationUrl": "https://auth.openai.com/oauth/authorize?client_id=goat&state=secret-state-xyz",
            "expiresAt": null,
            "message": null,
            "interaction": {
                "type": "credentials",
                "id": "cred-1",
                "fields": [{"name": "apiKey", "label": "API key", "secret": true}],
            },
        })),
        ..Machine::default()
    };
    let host = fake_host(new_host_flags(), &[(HERE, "Laptop")], [("", machine)]).await;
    let cmd = args::ProviderCommand::Login {
        account: Some("codex-2".into()),
        resume: None,
        handoff: None,
        host: None,
    };
    let said = Arc::new(Mutex::new(Vec::new()));
    let outcome = super::provider_cmd::execute_with_console(&host.script.data_dir, &cmd, &|| {
        super::console::Console::for_test(false, true, Some(said.clone()), None)
    })
    .await;

    // Must NOT cancel the active sign-in flow!
    assert!(
        host.sent("provider_auth_cancel").is_empty(),
        "agent thread shell must preserve active sign-in flow: {:?}",
        host.sent("provider_auth_cancel")
    );
    assert_eq!(outcome.exit_code(), crate::cli::EXIT_NEEDS_APPROVAL);

    let cli_cmd = args::CliCommand::Provider(cmd.clone());
    let json_out = crate::cli::output::format_outcome(&outcome, Some(&cli_cmd), true);
    assert_eq!(json_out.exit_code, crate::cli::EXIT_NEEDS_APPROVAL);
    let parsed: Value = serde_json::from_str(&json_out.stdout).unwrap();
    assert_eq!(parsed["status"], "needs_person", "{parsed}");
    assert_eq!(parsed["needs_person"], true, "{parsed}");
    assert_eq!(parsed["signedIn"], false, "{parsed}");
    assert_eq!(parsed["flowId"], "flow-agent-42", "{parsed}");
    assert_eq!(parsed["origin"], "https://auth.openai.com", "{parsed}");
    assert!(
        parsed["resumeCommand"]
            .as_str()
            .unwrap_or("")
            .contains("--resume flow-agent-42"),
        "{parsed}"
    );
    assert!(
        !json_out.stdout.contains("secret-state-xyz"),
        "full OAuth URL must never leak into thread JSON output: {}",
        json_out.stdout
    );

    let human_out = crate::cli::output::format_outcome(&outcome, Some(&cli_cmd), false);
    assert_eq!(human_out.exit_code, crate::cli::EXIT_NEEDS_APPROVAL);
    assert!(
        human_out.stdout.contains("flow-agent-42"),
        "{}",
        human_out.stdout
    );
    assert!(
        human_out.stdout.contains("https://auth.openai.com"),
        "{}",
        human_out.stdout
    );
    assert!(
        human_out
            .stdout
            .contains("goat2 provider login codex-2 --resume flow-agent-42"),
        "{}",
        human_out.stdout
    );
    assert!(!human_out.stdout.contains("secret-state-xyz"));

    // Outside an agent thread, a non-interactive terminal still cancels the flow and errors.
    host.script.seen.lock().unwrap().clear();
    let non_thread =
        super::provider_cmd::execute_with_console(&host.script.data_dir, &cmd, &|| {
            super::console::Console::for_test(false, false, Some(said.clone()), None)
        })
        .await;
    assert_eq!(non_thread.exit_code(), crate::cli::EXIT_ERROR);
    assert_eq!(host.sent("provider_auth_cancel").len(), 1);
}

#[tokio::test]
async fn login_resume_attaches_to_existing_flow_without_restarting_and_completes() {
    let mut machine = Machine::default();
    machine.providers[1]["authFlow"] = json!({
        "instanceId": "codex-2",
        "phase": "waiting",
        "flowId": "flow-resume-99",
        "authorizationUrl": "https://auth.openai.com/oauth/authorize?state=s99",
        "expiresAt": null,
        "message": null,
        "interaction": {
            "type": "credentials",
            "id": "cred-resume",
            "fields": [{"name": "apiKey", "label": "API key", "secret": true}],
        },
    });
    let host = fake_host(new_host_flags(), &[(HERE, "Laptop")], [("", machine)]).await;

    // Missing flow id -> sign_in_flow_not_found without starting any new flow.
    let missing = host
        .json(&["provider", "login", "--resume", "flow-unknown"])
        .await;
    assert_eq!(missing["exit"], 1, "{missing}");
    assert_eq!(missing["code"], "sign_in_flow_not_found", "{missing}");
    assert!(host.sent("provider_auth_start").is_empty());

    // Wrong account for the flow id -> sign_in_flow_not_found without starting any new flow.
    let wrong_account = host
        .json(&["provider", "login", "codex", "--resume", "flow-resume-99"])
        .await;
    assert_eq!(wrong_account["exit"], 1, "{wrong_account}");
    assert_eq!(
        wrong_account["code"], "sign_in_flow_not_found",
        "{wrong_account}"
    );
    assert!(host.sent("provider_auth_start").is_empty());

    // Resuming by flow_id alone resolves codex-2, skips provider_auth_start, sends credentials, and succeeds.
    host.script.seen.lock().unwrap().clear();
    let cmd = args::ProviderCommand::Login {
        account: None,
        resume: Some("flow-resume-99".into()),
        handoff: None,
        host: None,
    };
    let said = Arc::new(Mutex::new(Vec::new()));
    let outcome = super::provider_cmd::execute_with_console(&host.script.data_dir, &cmd, &|| {
        super::console::Console::for_test(
            true,
            false,
            Some(said.clone()),
            Some(vec!["typed-resume-secret".into()]),
        )
    })
    .await;
    assert!(
        host.sent("provider_auth_start").is_empty(),
        "--resume must not start a brand-new flow"
    );
    let responds = host.sent("provider_auth_respond");
    assert_eq!(responds.len(), 1, "{responds:?}");
    assert_eq!(responds[0]["instanceId"], "codex-2");
    assert_eq!(responds[0]["flowId"], "flow-resume-99");
    assert_eq!(responds[0]["interactionId"], "cred-resume");

    let cli_cmd = args::CliCommand::Provider(cmd);
    let out = crate::cli::output::format_outcome(&outcome, Some(&cli_cmd), true);
    assert_eq!(out.exit_code, crate::cli::EXIT_OK, "{}", out.stdout);
    let parsed: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(parsed["status"], "ok", "{parsed}");
    assert_eq!(parsed["signedIn"], true, "{parsed}");
    assert_eq!(parsed["resumed"], true, "{parsed}");
    assert_eq!(parsed["flowId"], "flow-resume-99", "{parsed}");
    assert_eq!(parsed["account"]["instanceId"], "codex-2", "{parsed}");
    assert!(!out.stdout.contains("typed-resume-secret"));
}

#[tokio::test]
async fn login_resume_on_remote_host_forwards_machine_and_add_login_in_thread_preserves_flow() {
    let mut studio = Machine::default();
    studio.providers[1]["authFlow"] = json!({
        "instanceId": "codex-2",
        "phase": "waiting",
        "flowId": "flow-remote-7",
        "authorizationUrl": "https://auth.openai.com/oauth/authorize?state=rem-secret",
        "expiresAt": null,
        "message": null,
        "interaction": {
            "type": "credentials",
            "id": "cred-remote",
            "fields": [{"name": "apiKey", "label": "API key", "secret": true}],
        },
    });
    let local_add = Machine {
        auth_start_state: Some(json!({
            "instanceId": "codex-3",
            "phase": "waiting",
            "flowId": "flow-add-thread-1",
            "authorizationUrl": "https://auth.openai.com/oauth/authorize?state=add-secret",
            "expiresAt": null,
            "message": null,
            "interaction": {
                "type": "credentials",
                "id": "cred-add",
                "fields": [{"name": "apiKey", "label": "API key", "secret": true}],
            },
        })),
        ..Machine::default()
    };
    let host = fake_host(
        new_host_flags(),
        &[(HERE, "Laptop"), (STUDIO, "Mac Studio")],
        [("", local_add), (STUDIO, studio)],
    )
    .await;

    // 1. Remote `--resume` forwards `machine` and completes without starting a new flow.
    let remote_cmd = args::ProviderCommand::Login {
        account: None,
        resume: Some("flow-remote-7".into()),
        handoff: None,
        host: Some("Mac Studio".into()),
    };
    let said = Arc::new(Mutex::new(Vec::new()));
    let remote_outcome =
        super::provider_cmd::execute_with_console(&host.script.data_dir, &remote_cmd, &|| {
            super::console::Console::for_test(
                true,
                false,
                Some(said.clone()),
                Some(vec!["remote-secret-val".into()]),
            )
        })
        .await;
    assert!(host.sent("provider_auth_start").is_empty());
    let responds = host.sent("provider_auth_respond");
    assert_eq!(responds.len(), 1, "{responds:?}");
    assert_eq!(responds[0]["machine"]["nodeId"], STUDIO);
    assert_eq!(responds[0]["flowId"], "flow-remote-7");
    let cli_cmd = args::CliCommand::Provider(remote_cmd);
    let out = crate::cli::output::format_outcome(&remote_outcome, Some(&cli_cmd), true);
    assert_eq!(out.exit_code, crate::cli::EXIT_OK, "{}", out.stdout);
    let parsed: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(parsed["machine"]["nodeId"], STUDIO, "{parsed}");
    assert_eq!(parsed["resumed"], true, "{parsed}");
    assert_eq!(parsed["flowId"], "flow-remote-7", "{parsed}");

    // 2. Remote `--resume` inside an agent thread shell emits `--host <nodeId>` in `resumeCommand`.
    host.script.seen.lock().unwrap().clear();
    host.script
        .machines
        .lock()
        .unwrap()
        .get_mut(STUDIO)
        .unwrap()
        .providers[1]["authFlow"] = json!({
        "instanceId": "codex-2",
        "phase": "waiting",
        "flowId": "flow-remote-8",
        "authorizationUrl": "https://auth.openai.com/oauth/authorize?state=rem-secret-8",
        "expiresAt": null,
        "message": null,
        "interaction": {
            "type": "credentials",
            "id": "cred-remote-8",
            "fields": [{"name": "apiKey", "label": "API key", "secret": true}],
        },
    });
    let remote_thread_cmd = args::ProviderCommand::Login {
        account: Some("codex-2".into()),
        resume: Some("flow-remote-8".into()),
        handoff: None,
        host: Some("Mac Studio".into()),
    };
    let remote_handoff = super::provider_cmd::execute_with_console(
        &host.script.data_dir,
        &remote_thread_cmd,
        &|| super::console::Console::for_test(false, true, Some(said.clone()), None),
    )
    .await;
    assert!(host.sent("provider_auth_cancel").is_empty());
    let cli_cmd = args::CliCommand::Provider(remote_thread_cmd);
    let handoff_out = crate::cli::output::format_outcome(&remote_handoff, Some(&cli_cmd), true);
    assert_eq!(handoff_out.exit_code, crate::cli::EXIT_NEEDS_APPROVAL);
    let handoff_json: Value = serde_json::from_str(&handoff_out.stdout).unwrap();
    assert_eq!(handoff_json["needs_person"], true, "{handoff_json}");
    assert_eq!(handoff_json["flowId"], "flow-remote-8", "{handoff_json}");
    assert_eq!(
        handoff_json["origin"], "https://auth.openai.com",
        "{handoff_json}"
    );
    assert_eq!(
        handoff_json["resumeCommand"],
        format!("goat2 provider login codex-2 --resume flow-remote-8 --host {STUDIO}"),
        "{handoff_json}"
    );
    assert!(!handoff_out.stdout.contains("rem-secret-8"));

    // 3. `provider add codex --login` inside an agent thread shell adds the account and hands off non-destructively.
    host.script.seen.lock().unwrap().clear();
    let add_cmd = args::ProviderCommand::Add {
        driver: "codex".into(),
        alias: Some("Added".into()),
        login: true,
        host: None,
    };
    let add_handoff =
        super::provider_cmd::execute_with_console(&host.script.data_dir, &add_cmd, &|| {
            super::console::Console::for_test(false, true, Some(said.clone()), None)
        })
        .await;
    assert!(host.sent("provider_auth_cancel").is_empty());
    let add_cli_cmd = args::CliCommand::Provider(add_cmd);
    let add_json_out = crate::cli::output::format_outcome(&add_handoff, Some(&add_cli_cmd), true);
    assert_eq!(add_json_out.exit_code, crate::cli::EXIT_NEEDS_APPROVAL);
    let add_json: Value = serde_json::from_str(&add_json_out.stdout).unwrap();
    assert_eq!(add_json["added"], true, "{add_json}");
    assert_eq!(add_json["signedIn"], false, "{add_json}");
    assert_eq!(add_json["needs_person"], true, "{add_json}");
    assert_eq!(add_json["flowId"], "flow-add-thread-1", "{add_json}");
    assert_eq!(add_json["origin"], "https://auth.openai.com", "{add_json}");
    assert!(!add_json_out.stdout.contains("add-secret"));
    let add_human_out = crate::cli::output::format_outcome(&add_handoff, Some(&add_cli_cmd), false);
    assert_eq!(add_human_out.exit_code, crate::cli::EXIT_NEEDS_APPROVAL);
    assert!(
        add_human_out.stdout.contains("Added"),
        "{}",
        add_human_out.stdout
    );
    assert!(
        add_human_out.stdout.contains("flow-add-thread-1"),
        "{}",
        add_human_out.stdout
    );
}
