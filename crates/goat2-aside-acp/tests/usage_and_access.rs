//! Usage, account selection, diagnostics and the Remote Control allowlist of `aside-acp`.

#[allow(dead_code)]
mod support;

use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::routing::{get, post};
use axum::{Json, Router};
#[cfg(unix)]
use goat2_aside_acp::config::AsideAcpConfig;
use goat2_aside_acp::remote::RemoteControlClient;
#[cfg(unix)]
use serde_json::Value;
use serde_json::json;
use support::serve_remote;
#[cfg(unix)]
use support::{TestClient, cli_config, fake_cli, serve};
use tokio::sync::Mutex;

/// The `_meta` of the model option a new session answers with.
#[cfg(unix)]
async fn new_session_model_meta(config: AsideAcpConfig) -> Value {
    let answer = new_session_answer(config);
    let answer = tokio::time::timeout(std::time::Duration::from_secs(15), answer)
        .await
        .expect("session/new answers");
    model_meta(&answer)
}

#[cfg(unix)]
fn model_meta(answer: &Value) -> Value {
    answer["result"]["configOptions"]
        .as_array()
        .and_then(|options| options.iter().find(|o| o["id"] == "model"))
        .expect("model option")["_meta"]
        .clone()
}

#[cfg(unix)]
async fn new_session_answer(config: AsideAcpConfig) -> Value {
    let mut client = TestClient::start(config);
    let request = json!({"cwd": ""});
    client.send_request("session/new", request).await;
    // Without a time limit, as a test moves the clock.
    let line = client.reader.next_line().await;
    let line = line.expect("read").expect("a line");
    serde_json::from_str(&line).expect("json")
}

/// The answer to a first message, and what came before it.
#[cfg(unix)]
async fn one_turn(config: AsideAcpConfig, text: &str) -> (Value, Vec<Value>) {
    let mut client = TestClient::start(config);
    let (opened, _) = client.call("session/new", json!({"cwd": ""})).await;
    let session = &opened["result"]["sessionId"];
    let prompt = json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]});
    let turn = client.call("session/prompt", prompt).await;
    client.shutdown().await;
    turn
}

/// Waits (bounded) until the fake child wrote `path`.
#[cfg(unix)]
async fn wait_for_file(path: std::path::PathBuf) {
    let appeared = tokio::task::spawn_blocking(move || {
        (0..1000).any(|_| {
            if !path.exists() {
                // discipline-allow: test-fixed-sleep bounded readiness poll for the fake child's start marker
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            path.exists()
        })
    })
    .await
    .expect("poll");
    assert!(appeared, "the fake child never started");
}

/// Moves the clock and stops it. A running blocking task keeps a paused clock from advancing by itself.
#[cfg(unix)]
async fn move_clock(ms: u64) -> (std::sync::mpsc::Sender<()>, tokio::task::JoinHandle<()>) {
    let (hold, held) = std::sync::mpsc::channel::<()>();
    let holder = tokio::task::spawn_blocking(move || {
        let _ = held.recv();
    });
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_millis(ms)).await;
    (hold, holder)
}

/// The billing reply can take 15 s. The clock is moved by hand once the child runs, so the test
/// neither waits that long nor depends on how loaded the machine is.
#[cfg(unix)]
#[tokio::test]
async fn a_usage_reply_that_takes_seventeen_seconds_is_still_read() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (started, release) = (dir.path().join("started"), dir.path().join("release"));
    let cli = fake_cli(
        dir.path(),
        &format!(
            r#"[ "$1" != usage ] || : > "{}"
while [ ! -e "{}" ]; do sleep 0.02; done
echo '{{"plan":{{"slug":"pro","name":"Pro"}},"weekly":{{"remainingPercent":64}}}}'"#,
            started.display(),
            release.display()
        ),
    );
    let session = tokio::spawn(new_session_answer(cli_config(dir.path(), cli)));
    wait_for_file(started).await;

    let (hold, holder) = move_clock(17_000).await;
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    std::fs::write(&release, "").expect("release");
    tokio::time::resume();
    drop(hold);
    holder.await.expect("holder");

    let meta = model_meta(&session.await.expect("session"));
    assert_eq!(meta["catalogVerified"], json!(true), "{meta}");
    assert_eq!(meta["usage"]["remainingPercent"], 64);
}

/// A switch in the app during a check is seen by the next session. The account Aside then names stays, with
/// its models, when its plan comes too late and `accounts.json` says something else by then.
#[cfg(unix)]
#[tokio::test]
async fn each_session_uses_the_account_aside_names_for_it() {
    for setting in [None, Some("default")] {
        sessions_follow_the_app(setting).await;
        tokio::time::resume();
    }
}

#[cfg(unix)]
async fn sessions_follow_the_app(setting: Option<&str>) {
    let health = Json(json!({"service": "aside-daemon", "ready": true}));
    let (app, server) = serve(Router::new().route("/health", get(|| async { health }))).await;
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, started) = (dir.path().join("aside-home"), dir.path().join("started"));
    for id in ["0", "1"] {
        let folder = home.join("u").join(id);
        std::fs::create_dir_all(&folder).expect("account");
        let models = json!({"providers": {format!("of-u{id}"): {"models": [{"id": "m"}]}}});
        std::fs::write(folder.join("models.json"), models.to_string()).expect("models");
    }
    let file = home.join("accounts.json");
    let current = |id: u8| json!({"currentAccountId": id, "accounts": [{"id": 0}, {"id": 1}]});
    std::fs::write(&file, current(0).to_string()).expect("accounts");
    let (path, first, second) = (file.display(), current(0), current(1));
    let body = format!(
        r#"case "$*" in
  account*) cat "{path}" ;;
  usage*u0) echo '{second}' > "{path}"; echo '{{"plan":{{"name":"Pro"}}}}' ;;
  usage*u1) echo '{first}' > "{path}"; : > "{}"; exec sleep 30 ;;
esac"#,
        started.display()
    );
    let mut client = TestClient::start(AsideAcpConfig {
        account: setting.map(str::to_owned),
        aside_home: Some(home),
        local_app: Some(app),
        ..cli_config(dir.path(), fake_cli(dir.path(), &body))
    });
    let (answer, _) = client.call("session/new", json!({"cwd": ""})).await;
    assert_eq!(model_meta(&answer)["account"], "u0", "{answer}");

    client.send_request("session/new", json!({"cwd": ""})).await;
    wait_for_file(started).await;
    let (hold, holder) = move_clock(19_100).await;
    let answer = loop {
        // Without a time limit, as the test moved the clock.
        let line = client.reader.next_line().await.expect("read");
        let message: Value = serde_json::from_str(&line.expect("a line")).expect("json");
        if message.get("method").is_none() {
            break message;
        }
    };
    drop(hold);
    holder.await.expect("holder");
    let meta = model_meta(&answer);
    assert_eq!(meta["diagnostic"]["kind"], "internal", "{meta}");
    assert_eq!(meta["account"], "u1", "{meta}");
    let sources = meta["providerSources"].to_string();
    assert!(sources.contains("of-u1") && !sources.contains("of-u0"));
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn cli_usage_carries_used_percent_add_on_credits_and_the_trial() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cli = fake_cli(
        dir.path(),
        r#"echo '{"plan":{"slug":"pro","name":"Pro","is_trial":true},"weekly":{"usedPercent":37.5,"resetsAt":"2027-01-01T00:00:00Z"},"addOnCredits":12.5}'"#,
    );
    let meta = new_session_model_meta(cli_config(dir.path(), cli)).await;
    let usage = &meta["usage"];
    assert_eq!(usage["usedPercent"], 37, "{meta}");
    assert_eq!(usage["remainingPercent"], 63, "{meta}");
    assert_eq!(usage["addOnCredits"], 12.5, "{meta}");
    assert_eq!(usage["isTrial"], true, "{meta}");
    let source = &meta["providerSources"][0];
    assert_eq!(source["label"], "Aside Pro Trial", "{meta}");
    assert_eq!(source["status"], "63% · 12.5 add-on credits", "{meta}");
}

#[tokio::test]
async fn the_subscription_reply_carries_the_same_facts() {
    let app = Router::new().route(
        "/billing/v2/subscription",
        get(|| async {
            Json(json!({
                "subscription": {"plan": {"slug": "pro", "name": "Pro"}, "is_trial": true},
                "credit": {"used_percent": 20, "refresh_at": "2027-01-01T00:00:00Z"},
                "add_on_credits": "3"
            }))
        }),
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let (config, server) = serve_remote(dir.path(), app).await;
    let client = RemoteControlClient::from_config(&config).expect("client");
    let usage = serde_json::to_value(client.fetch_usage().await.expect("usage")).expect("json");
    assert_eq!(usage["usedPercent"], 20, "{usage}");
    assert_eq!(usage["remainingPercent"], 80, "{usage}");
    assert_eq!(usage["addOnCredits"], 3, "{usage}");
    assert_eq!(usage["isTrial"], true, "{usage}");
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn a_closed_browser_and_a_signed_out_account_are_told_apart() {
    for (script, kind) in [
        (
            "echo \"Error: Aside isn't running. Open Aside and sign in first.\" >&2; exit 1",
            "browser_closed",
        ),
        (
            "echo 'Error: You are not signed in. Run aside login.' >&2; exit 1",
            "signed_out",
        ),
        ("echo '{\"error\":\"Not signed in\"}'", "signed_out"),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let cli = fake_cli(dir.path(), script);
        let meta = new_session_model_meta(cli_config(dir.path(), cli)).await;
        assert_eq!(meta["catalogVerified"], json!(false), "{script}: {meta}");
        assert_eq!(meta["diagnostic"]["kind"], kind, "{script}: {meta}");
    }
}

/// A closed app is asked nothing, and an old CLI not for usage. In a running one the account of turns
/// counts, which `aside usage` alone does not name after `aside login`.
#[cfg(unix)]
#[tokio::test]
async fn a_check_opens_nothing_and_reads_the_account_that_turns_use() {
    let health = Router::new().route(
        "/health",
        get(|| async { Json(json!({"service": "aside-daemon", "ready": true})) }),
    );
    let (open, server) = serve(health).await;
    let closed = "http://127.0.0.1:9";
    let (current, old) = ("2.26.1229.110", "1.26.906.1630");
    let (first, chosen) = (json!("other_account_signed_in"), Value::Null);
    let ask_first = "account list --json|usage --json --account u0";
    let ask_chosen = "usage --json --account u1:Work";
    for (app, version, account, kind, asked) in [
        (closed, current, None, json!("browser_closed"), ""),
        (&open, old, None, json!("cli_outdated"), ""),
        (&open, current, None, first, ask_first),
        (&open, current, Some("u1:Work"), chosen, ask_chosen),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("argv.log");
        let cli = fake_cli(
            dir.path(),
            &format!(
                r#"echo "$*" >> "{}"
case "$*" in
  exec*odd) printf 'Signed in with quota left: 40%% on port 54290 é%.0s' $(seq 900) >&2; exit 1 ;;
  exec*expired) echo "Error: The openai-codex sign-in has expired. Sign in again." >&2; exit 1 ;;
  exec*) [ {version} != {old} ] || {{ echo "Warning: aside login" >&2; echo "error: unknown option '--agent'" >&2; exit 1; }}
    echo "created new session: ses_1" >&2 ;;
  "session inspect"*) echo '{{"session":{{"contextWindow":{{"usedTokens":7}}}}}}' ;;
  "account list --json") echo '{{"currentAccountId":0,"accounts":[{{"id":0}},{{"id":1,"hasSession":true}}]}}' ;;
  *u0) echo 'Error: Account u0 is signed out. Sign in to it in Aside Browser.' >&2; exit 1 ;;
  *) echo '{{"plan":{{"name":"Pro"}}}}' ;;
esac"#,
                log.display()
            ),
        );
        let script = std::fs::read_to_string(&cli).expect("script");
        let cmd = ["aside usage", "aside [options]"][usize::from(version == old)];
        let script = script.replace(current, version).replace("aside usage", cmd);
        std::fs::write(&cli, script).expect("version");
        let cfg = AsideAcpConfig {
            account: account.map(str::to_owned),
            local_app: Some(app.to_owned()),
            ..cli_config(dir.path(), cli)
        };
        let meta = new_session_model_meta(cfg.clone()).await;
        assert_eq!(meta["diagnostic"]["kind"], kind, "{meta}");
        assert_eq!(meta["cliVersion"], version, "{meta}");
        // Only a question about the account names it, and nothing the browser profile.
        let named = asked
            .rsplit_once("--account ")
            .map(|(_, account)| &account[..2]);
        assert_eq!(meta["account"].as_str(), named, "{meta}");
        assert!(!meta.to_string().contains("Work"), "{meta}");
        if app == closed {
            // Nobody has opened Aside here, so "closed" alone would not say what to do.
            let home = dir.path().join("aside-home");
            let cfg = AsideAcpConfig {
                aside_home: Some(home.clone()),
                ..cfg.clone()
            };
            let meta = new_session_model_meta(cfg.clone()).await;
            assert_eq!(meta["diagnostic"]["kind"], "not_set_up", "{meta}");
            std::fs::create_dir_all(home.join("u/0")).expect("account");
            let meta = new_session_model_meta(cfg).await;
            assert_eq!(meta["diagnostic"]["kind"], "browser_closed", "{meta}");
        }
        let calls = std::fs::read_to_string(&log).unwrap_or_default();
        // The skills are asked for beside the account.
        let counts = |call: &&str| !call.starts_with("skills");
        let calls: Vec<_> = calls.lines().filter(counts).collect();
        assert_eq!(calls.join("|"), asked);
        let (answer, updates) = one_turn(cfg.clone(), "go").await;
        let said = answer["error"]["message"].as_str().unwrap_or_default();
        let too_old = said.starts_with("Aside CLI 1.26.906.1630 is too old for GOAT. Update");
        assert_eq!(too_old, version == old, "{answer}");
        let sized = updates.iter().any(|u| u["params"]["update"]["used"] == 7);
        assert_eq!(sized, app == open && version == current, "{updates:?}");
        if version == current {
            // Any text can stand there, so no word of it means something, and it is cut inside a line.
            let (answer, _) = one_turn(cfg.clone(), "odd").await;
            let error = &answer["error"];
            assert_eq!(error["data"]["kind"], "internal", "{answer}");
            let said = error["message"].as_str().expect("message");
            assert!(said.starts_with("Signed in with quota") && said.len() <= 4096);

            let home = dir.path().join("connected");
            std::fs::create_dir_all(home.join("u/1")).expect("account");
            let models = r#"{"providers":{"openai-codex":{"models":[{"id":"m"}]}}}"#;
            std::fs::write(home.join("u/1/models.json"), models).expect("models");
            let cfg = AsideAcpConfig {
                aside_home: Some(home),
                account: Some("u1".to_owned()),
                ..cfg.clone()
            };
            let (answer, _) = one_turn(cfg.clone(), "expired").await;
            let said = &answer["error"]["message"];
            assert_eq!(said, "The ChatGPT sign-in has expired.", "{answer}");
            let source = new_session_model_meta(cfg).await["providerSources"][0].take();
            assert_eq!(source["status"], "Sign in again", "{source}");
            assert_eq!(source["available"], false, "{source}");
        }
        std::fs::remove_file(&log).expect("log");
        if app == closed {
            let report = goat2_aside_acp::ext::collect_diagnostics(&cfg).await;
            let errors = report.discovery_errors.iter();
            let kinds: Vec<_> = errors.map(|error| json!(error.kind)).collect();
            assert_eq!(kinds, [kind.clone(), kind.clone(), kind]);
            assert!(!log.exists(), "nothing was asked");
        }
    }
    server.abort();
}

/// The CLI refuses an account selector beside a token, which names its own account.
#[cfg(unix)]
#[tokio::test]
async fn the_account_selector_is_left_out_only_while_a_token_is_active() {
    for (token, selected) in [
        (None, true),
        (Some("  "), true),
        (Some("test-rc-token"), false),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("argv.log");
        let cli = fake_cli(
            dir.path(),
            &format!(
                r#"echo "$*" >> "{}"
case "$1" in
  usage) echo '{{"plan":{{"slug":"pro","name":"Pro"}},"weekly":{{"remainingPercent":64}}}}' ;;
  *) echo '{{"outcome":"ok"}}' ;;
esac"#,
                log.display()
            ),
        );
        let cfg = AsideAcpConfig {
            api_token: token.map(str::to_owned),
            // Nothing listens there: Remote Control fails at once and the CLI answers.
            api_url: "http://127.0.0.1:9".to_owned(),
            account: Some("u0".to_owned()),
            ..cli_config(dir.path(), cli)
        };
        goat2_aside_acp::cli::stop_session(&cfg, "ses_1")
            .await
            .expect("stop");
        goat2_aside_acp::cli::delete_session(&cfg, "ses_1")
            .await
            .expect("delete");
        let _ = new_session_model_meta(cfg).await;
        let calls = std::fs::read_to_string(&log).expect("argv log");
        // The skill list is asked for beside the usage and may come later.
        let needed = calls.lines().filter(|call| !call.starts_with("skills"));
        assert_eq!(needed.count(), 3, "{calls}");
        for call in calls.lines() {
            assert_eq!(call.contains("--account u0"), selected, "{token:?}: {call}");
        }
    }
}

#[tokio::test]
async fn remote_control_sends_only_allowlisted_procedures() {
    type Calls = Arc<Mutex<Vec<String>>>;
    let calls = Calls::default();
    let app = Router::new()
        .route(
            "/remote/hosts/{host_id}/trpc/{procedure}",
            post(
                |State(calls): State<Calls>,
                 AxumPath((_, procedure)): AxumPath<(String, String)>| async move {
                    calls.lock().await.push(procedure);
                    Json(json!({"result": []}))
                },
            ),
        )
        .with_state(Arc::clone(&calls));
    let dir = tempfile::tempdir().expect("tempdir");
    let (config, server) = serve_remote(dir.path(), app).await;
    let client = RemoteControlClient::from_config(&config).expect("client");
    for procedure in [
        "agents.list",
        "settings.listFolderGrants",
        "settings.revokeFolderGrant",
        "settings.listAppGrants",
        "settings.revokeAppGrant",
    ] {
        client
            .trpc_call("host-1", procedure, json!({}))
            .await
            .unwrap_or_else(|e| panic!("{procedure}: {e}"));
    }
    for procedure in [
        "settings.addFolderGrant",
        "settings.addAppGrant",
        "settings.listFolderGrants/../x",
        "settings.listAppGrants/../x",
        "",
    ] {
        let refused = client.trpc_call("host-1", procedure, json!({})).await;
        assert!(refused.is_err(), "{procedure:?} must not be sent");
    }
    assert_eq!(
        *calls.lock().await,
        [
            "agents.list",
            "settings.listFolderGrants",
            "settings.revokeFolderGrant",
            "settings.listAppGrants",
            "settings.revokeAppGrant",
        ]
    );
    server.abort();
}

/// The CLI can repeat the token in an error, in a form no pattern knows.
#[cfg(unix)]
#[tokio::test]
async fn a_token_the_cli_repeats_never_reaches_the_session() {
    let token = "opaque value 99887766";
    for script in [
        format!("echo 'Not signed in: {token}' >&2; exit 1"),
        format!(r#"echo '{{"error":"Not signed in: {token}"}}'"#),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg = AsideAcpConfig {
            api_token: Some(token.to_owned()),
            api_url: "http://127.0.0.1:9".to_owned(),
            ..cli_config(dir.path(), fake_cli(dir.path(), &script))
        };
        let meta = new_session_model_meta(cfg).await;
        assert_eq!(meta["diagnostic"]["kind"], "signed_out", "{meta}");
        assert!(!meta.to_string().contains("99887766"), "{meta}");
    }
}

/// Remote Control that never answers leaves the CLI its whole wait inside the host's check.
#[cfg(unix)]
#[tokio::test]
async fn a_silent_remote_control_hands_over_to_the_cli_within_seventeen_seconds() {
    let dir = tempfile::tempdir().expect("tempdir");
    let asked = dir.path().join("asked");
    let marker = asked.clone();
    let app = Router::new().route(
        "/remote/hosts",
        get(move || async move {
            std::fs::write(&marker, "").expect("marker");
            std::future::pending::<()>().await;
        }),
    );
    let (config, server) = serve_remote(dir.path(), app).await;
    let started = dir.path().join("started");
    let cli = fake_cli(
        dir.path(),
        &format!(
            r#"[ "$1" != usage ] || : > "{}"; echo '{{"plan":{{"name":"Pro"}}}}'"#,
            started.display()
        ),
    );
    let session = tokio::spawn(new_session_answer(AsideAcpConfig {
        aside_bin: cli,
        ..config
    }));
    wait_for_file(asked).await;
    let (hold, holder) = move_clock(17_100).await;
    // The clock stands still here, so only a wait that is over lets the CLI start.
    wait_for_file(started).await;
    tokio::time::resume();
    drop(hold);
    holder.await.expect("holder");
    let meta = model_meta(&session.await.expect("session"));
    assert_eq!(meta["transport"], "cli_fallback", "{meta}");
    server.abort();
}

/// A notice ends the answer before it, so it comes before the first text or in the next turn.
#[cfg(unix)]
#[tokio::test]
async fn an_aside_without_goat_tools_is_noticed_once_and_never_inside_an_answer() {
    for (is_late, printed, state, exit, at, next) in [
        (false, "missing", json!("missing"), 0, Some(0), None),
        // The look that came too late is told in the next turn, without waiting for another one.
        (true, "off", json!("off"), 0, None, Some(0)),
        // A turn that fails has told it too.
        (false, "no_tools", json!("no_tools"), 1, Some(0), None),
        (false, "connected", json!("connected"), 0, None, None),
        (false, "Error: no such setting", Value::Null, 0, None, None),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        // The look and the answer wait for each other, so that a slow computer keeps their order.
        let script = format!(
            "cd '{}'; after() {{ until [ -e $1 ]; do sleep 0.02; done; sleep 0.3; }}
            case $1 in repl) case $* in *127.0.0.1:2/mcp*) if {is_late} && [ ! -e again ]; then after begun; fi; [ -e slow ] && sleep 9; echo '{printed}'; touch looked ;; esac ;;
            exec|session) echo 'created new session: ses_1' >&2
            if {is_late} && [ ! -e again ]; then printf 'The first '; touch begun; after looked; else after looked; printf 'The first '; fi
            sleep 0.1; printf 'half.'; exit {exit} ;; esac",
            dir.path().display()
        );
        let cfg = AsideAcpConfig {
            goat_mcp_url: Some("http://127.0.0.1:2/mcp".to_owned()),
            ..cli_config(dir.path(), fake_cli(dir.path(), &script))
        };
        let mut client = TestClient::start(cfg.clone());
        let (opened, _) = client.call("session/new", json!({"cwd": ""})).await;
        let session = opened["result"]["sessionId"].clone();
        let prompt = json!({"sessionId": session, "prompt": [{"type": "text", "text": "go"}]});
        // The place of the notice among the texts of the answer.
        let place = |updates: Vec<Value>| {
            let kinds = updates.iter().map(|update| &update["params"]["update"]);
            // The engine drops a notice without a severity.
            let shown = |update: &&Value| {
                update["severity"] == "warning" || update["sessionUpdate"] == "agent_message_chunk"
            };
            let shown: Vec<_> = kinds.filter(shown).collect();
            (shown.iter()).position(|update| update["severity"] == "warning")
        };
        let first = client.call("session/prompt", prompt.clone()).await.1;
        assert_eq!(place(first), at, "{state}");
        let found = goat2_aside_acp::goat_tools::check(&cfg).await;
        assert_eq!(json!(found), state);
        std::fs::write(dir.path().join("again"), "").expect("again");
        if is_late {
            std::fs::write(dir.path().join("slow"), "").expect("slow");
            let same = client.call("session/prompt", prompt.clone()).await.1;
            assert_eq!(place(same), next, "{state}");
        }
        client.shutdown().await;
        let mut client = TestClient::start(cfg);
        let load = json!({"sessionId": session, "cwd": "", "mcpServers": []});
        client.call("session/resume", load).await;
        let second = client.call("session/prompt", prompt).await.1;
        assert_eq!(place(second), None, "{state}");
        client.shutdown().await;
    }
}
