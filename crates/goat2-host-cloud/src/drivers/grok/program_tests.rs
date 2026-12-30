//! The way of a signed-in account: real accounts and the real dispatcher, a grok that is a script, and git against a repository on
//! this machine. No test reaches Grok or GitHub.

use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{
    CloudAgentAccountState, CloudAgentProviderOverview, CloudAgentRequest, CloudAgentResult,
    CloudAgentSessionState, CommandError,
};
use goat2_engine_acp::agents::grok_slots::{GrokAuthSlot, GrokSlotStore};
use goat2_host_ports::cloud::{CloudCall, CloudRuntimePort};

use super::*;
use crate::cloud::CloudRuntimeDispatch;
use crate::drivers::KnownModels;
use crate::drivers::shared::testkit::{Kit, SLOW, eventually, script};

const ID: &str = "bc-11111111-2222-4333-8444-555555555555";
const KEYED: &str = "crsr_0123456789abcdef0123456789abcdef";

/// Notes each call, then does what the test wrote into a file named after the command.
const GROK: &str = r#"log=$(dirname "$0")/log
printf '%s' "$1 $2 $3" | head -1 >> "$log/calls"; echo >> "$log/calls"
case "$1 $2 $3" in
  "cloud send --help") . "$log/help" ;;
  "cloud send "*)
    printf '%s\n' "$@" > "$log/args"; env | cut -d= -f1 > "$log/env"; printf '%s' "$GROK_HOME" > "$log/home"
    # The Git settings of this machine can hold a credential, and its addresses are not for a test.
    export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
    { ls -A; echo --; git status --porcelain --untracked-files=all; echo --; git symbolic-ref HEAD; git rev-parse HEAD
      git remote get-url --push origin; git remote get-url origin; } > "$log/checkout" 2>&1
    . "$log/send" ;;
  "cloud get "*) printf '%s\n' "$GROK_HOME" >> "$log/get-homes"; . "$log/get" ;;
  "cloud transcript "*) . "$log/transcript" ;;
  *) echo paid > "$log/paid" ;;
esac"#;

struct Lab {
    kit: Kit,
    runtime: CloudRuntimeDispatch,
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let mut git = std::process::Command::new("git");
    for (name, _) in std::env::vars_os().filter(|(n, _)| n.to_string_lossy().starts_with("GIT_")) {
        git.env_remove(name);
    }
    let done = git
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8(done.stdout).unwrap().trim().to_owned()
}

/// github.com/acme/app as a bare repository with files on main and next, and a git that finds it there.
fn repository(dir: &Path) -> PathBuf {
    let work = dir.join("work");
    std::fs::create_dir_all(work.join("src")).unwrap();
    git(&work, &["init", "--quiet"]);
    std::fs::write(work.join(".envrc"), "touch ran").unwrap();
    std::fs::write(work.join("src/a.rs"), "a").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "--quiet", "-m", "one"]);
    git(&work, &["checkout", "--quiet", "-b", "next"]);
    git(&work, &["commit", "--quiet", "--allow-empty", "-m", "two"]);
    git(&work, &["checkout", "--quiet", "main"]);
    git(dir, &["clone", "--quiet", "--bare", "work", "app.git"]);
    let wrapped = dir.join("wrapped-git");
    script(
        &wrapped,
        &format!(
            "[ -e '{0}/log/slow-git' ] && exec sleep 600\nexport GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1\nexec git -c 'url.file://{0}/.insteadOf=https://github.com/acme/' \"$@\"",
            dir.display()
        ),
    );
    wrapped
}

/// Accounts "grok" and "grok-2", signed in to Grok Build each in its own slot, "out" without a sign-in and "keyed" with a key.
fn lab_with(change: impl FnOnce(&mut Program), time: Duration) -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let grok = dir.path().join("program");
    std::fs::create_dir(dir.path().join("log")).unwrap();
    script(&grok, GROK);
    let account = |id: &str| {
        json!({ "instanceId": id, "driver": "grok", "enabled": true, "config": { "binaryPath": grok },
            "environment": if id == "keyed" { json!([KEY]) } else { json!([]) } })
    };
    let accounts = json!(["grok", "grok-2", "out", "keyed"].map(account));
    let git = repository(dir.path());
    let kit = Kit::new(dir, &accounts, &json!({ "keyed": { KEY: KEYED } }));
    let slots = GrokSlotStore::under_data_dir(kit.dir.path());
    for id in ["grok", "grok-2"] {
        slots
            .save_slot_record(GrokAuthSlot::Unified, id, None, None)
            .unwrap();
    }
    let mut program = Program {
        git,
        start: Duration::from_secs(1),
        ask: SLOW,
        transcript: SLOW,
        send: SLOW,
    };
    change(&mut program);
    let driver = GrokCloud {
        program,
        ..GrokCloud::default()
    };
    let runtime = CloudRuntimeDispatch::with_drivers(kit.dir.path().into(), vec![Arc::new(driver)])
        .taking(time);
    let lab = Lab { kit, runtime };
    lab.does(
        "help",
        "echo 'Usage: grok.exe cloud send [OPTIONS]  --message <text>'",
    );
    lab.does("send", &format!("echo '{{\"bcId\":\"{ID}\"}}'"));
    lab.agent(&json!({ "status": "CREATING" }));
    lab.does("transcript", "exit 1");
    lab
}

fn lab() -> Lab {
    lab_with(|_| {}, SLOW * 3)
}

impl Lab {
    fn log(&self, name: &str) -> PathBuf {
        self.kit.dir.path().join("log").join(name)
    }
    fn does(&self, command: &str, body: &str) {
        std::fs::write(self.log(command), format!("{body}\n")).unwrap();
    }
    fn agent(&self, more: &Value) {
        let mut agent = json!({ "bcId": ID, "name": "Named by Grok", "branchName": null, "prUrl": null, "updatedAtMs": 1, "isArchived": false });
        for (name, value) in more.as_object().unwrap() {
            agent[name] = value.clone();
        }
        self.does("get", &format!("cat <<'END'\n{agent}\nEND"));
    }
    /// The commands since the last look, without the question for help.
    fn calls(&self) -> Vec<String> {
        let calls = self.kit.log("calls");
        let _ = std::fs::remove_file(self.log("calls"));
        let calls = calls.lines().filter(|call| !call.ends_with("--help"));
        calls
            .filter_map(|call| call.split(' ').nth(1).map(str::to_owned))
            .collect()
    }
    async fn run(&self, request: Value) -> Result<CloudAgentResult, CommandError> {
        let call = CloudCall {
            accounts: &self.kit.providers,
            holder: None,
        };
        let request: CloudAgentRequest = serde_json::from_value(request).unwrap();
        self.runtime.run(call, &request).await
    }
    async fn session(&self, request: Value) -> Result<CloudAgentSessionState, CommandError> {
        match self.run(request).await? {
            CloudAgentResult::Session { session, .. } => Ok(*session),
            other => panic!("not a session: {other:?}"),
        }
    }
    async fn spawn(&self, more: Value) -> Result<CloudAgentSessionState, CommandError> {
        let mut input = json!({ "providerId": "grokCloud", "prompt": "Fix it\n--push", "repos": [{ "remoteUrl": "git@github.com:acme/app.git" }] });
        for (name, value) in more.as_object().unwrap() {
            input[name] = value.clone();
        }
        self.session(json!({ "kind": "spawn", "input": input }))
            .await
    }
    async fn read(&self, id: &str) -> Result<CloudAgentSessionState, CommandError> {
        self.session(json!({ "kind": "session", "id": id, "refresh": true }))
            .await
    }
    async fn rows(&self) -> Vec<CloudAgentSessionState> {
        match self.run(json!({ "kind": "sessions" })).await.unwrap() {
            CloudAgentResult::Sessions { sessions, .. } => sessions,
            other => panic!("not a list: {other:?}"),
        }
    }
    async fn overview(&self) -> CloudAgentProviderOverview {
        match self.run(json!({ "kind": "overview" })).await.unwrap() {
            CloudAgentResult::Overview { mut providers } => providers.remove(0),
            other => panic!("not an overview: {other:?}"),
        }
    }
    fn slot(&self, id: &str) -> String {
        let slots = GrokSlotStore::under_data_dir(self.kit.dir.path());
        let home = slots.slot_home(GrokAuthSlot::Unified, id);
        home.to_string_lossy().into_owned()
    }
}

#[tokio::test]
async fn a_signed_in_account_is_ready_without_a_key() {
    let lab = lab();
    let overview = lab.overview().await;
    assert_eq!(overview.selected_instance_id.unwrap().as_str(), "grok");
    let states: Vec<_> = (overview.accounts.iter())
        .map(|account| (account.provider_instance_id.as_str(), &account.state))
        .collect();
    let (ready, missing) = (
        &CloudAgentAccountState::Ready,
        &CloudAgentAccountState::CredentialMissing,
    );
    let expected = [
        ("grok", ready),
        ("grok-2", ready),
        ("out", missing),
        ("keyed", ready),
    ];
    assert_eq!(states, expected);
    // The provider's entry says what a key allows, and an account that can do less says so itself.
    assert!(overview.capabilities.unwrap().steer);
    let own = |at: usize| overview.accounts[at].capabilities.as_ref();
    let signed_in = own(0).unwrap();
    assert_eq!((signed_in.send, signed_in.stop), (Some(false), Some(false)));
    assert_eq!(signed_in.operating_systems, ["linux"]);
    assert!(!signed_in.steer && own(3).is_none());

    let refused = lab.spawn(json!({ "providerInstanceId": "out" })).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.reason, "credential_missing");
    for way in ["Sign it in", KEY] {
        assert!(refused.message.contains(way), "{}", refused.message);
    }
    assert!(lab.calls().is_empty());
}

/// grok cloud send takes a model and no effort. The product name "grok-build" is no model it could take.
#[tokio::test]
async fn the_programs_models_are_offered_without_an_effort() {
    let lab = lab();
    let model = |id: &str, efforts: &[&str]| CloudAgentModel {
        id: id.into(),
        label: None,
        efforts: efforts.iter().map(|effort| (*effort).to_owned()).collect(),
    };
    let known = || KnownModels {
        cloud: vec![model("thinker", &["low", "high"])],
        program: vec![model("grok-build", &[]), model("grok-5", &["low", "high"])],
    };
    let driver = GrokCloud::default();
    let of = |id: &str| {
        let target = lab.kit.providers.cloud_target(id).unwrap();
        driver.models_of(Some(&target), known())
    };
    assert_eq!(of("grok"), [model("grok-5", &[])]);
    // With a key the API runs the agent, so only what the API named counts.
    assert_eq!(of("keyed"), [model("thinker", &["low", "high"])]);
}

#[tokio::test]
async fn an_account_in_private_inference_mode_starts_nothing() {
    let lab = lab();
    let file = lab.kit.dir.path().join("provider-instances.json");
    let mut accounts: Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    accounts[0]["config"]["grokPrivateInference"] = json!("true");
    let private = Kit::new(tempfile::tempdir().unwrap(), &accounts, &json!({}));
    let slots = GrokSlotStore::under_data_dir(private.dir.path());
    (slots.save_slot_record(GrokAuthSlot::Unified, "grok", None, None)).unwrap();
    let target = private.providers.cloud_target("grok").unwrap();
    let lacks = GrokCloud::default().missing(&target).unwrap();
    assert!(lacks.contains("Private Inference"), "{lacks}");
}

#[tokio::test]
async fn a_start_runs_in_an_empty_clean_checkout_of_the_asked_branch() {
    let lab = lab();
    let started = lab
        .spawn(
            json!({ "model": "composer-2.5", "title": "Mine", "providerInstanceId": "grok-2",
            "repos": [{ "remoteUrl": "https://github.com/acme/app", "branch": "next" }] }),
        )
        .await
        .unwrap();
    assert_eq!(started.session_id.as_deref(), Some(ID));
    assert_eq!(started.lifecycle, Lifecycle::Booting);
    assert_eq!(started.url, Some(format!("https://cursor.com/agents/{ID}")));
    let args = "cloud\nsend\n--format=json\n--message=Fix it\n--push\n--model=composer-2.5\n";
    assert_eq!(lab.kit.log("args"), args);
    let app = lab.kit.dir.path().join("app.git");
    let next = git(&app, &["rev-parse", "next"]);
    // Only Git's own folder, nothing to push, the branch and its commit. A push leads to a folder that does not exist.
    let checkout = lab.kit.log("checkout");
    let lines: Vec<&str> = checkout.lines().collect();
    let expected = [".git", "--", "--", "refs/heads/next", &next];
    assert_eq!(lines[..5], expected);
    assert!(
        lines[5].ends_with("/none") && !Path::new(lines[5]).exists(),
        "{checkout}"
    );
    assert_eq!(lines[6..], ["https://github.com/acme/app.git"]);
    // Its own slot, and no other way to sign in.
    assert_eq!(lab.kit.log("home"), lab.slot("grok-2"));
    assert_eq!(lab.kit.log("get-homes").trim(), lab.slot("grok-2"));
    assert_ne!(lab.slot("grok"), lab.slot("grok-2"));
    let names = lab.kit.log("env");
    let names: Vec<_> = names
        .lines()
        .filter(|name| {
            ["GROK_", "CURSOR_", "XAI_"]
                .iter()
                .any(|start| name.starts_with(start))
        })
        .collect();
    assert!(
        names
            .iter()
            .all(|name| ["GROK_HOME", "GROK_DISABLE_AUTOUPDATER"].contains(name)),
        "{names:?}"
    );
    assert_eq!(lab.calls(), ["send", "get"]);
}

/// Grok's program would run without the fence, and so would what it starts.
#[tokio::test]
async fn with_a_fence_nothing_starts() {
    use goat2_host_kit::fenced_start::test_support::FakeFence;
    let lab = lab();
    let (fence, _seen) = FakeFence::working().on_this_thread();
    let refused = lab.spawn(json!({})).await.unwrap_err();
    assert!(
        refused.message.contains("Vault fence"),
        "{}",
        refused.message
    );
    assert!(lab.calls().is_empty());
    assert!(fence.starts().is_empty());
}

#[tokio::test]
async fn a_start_the_program_cannot_make_is_refused_before_it_runs() {
    let lab = lab();
    let url = "https://github.com/acme/app";
    for (more, says) in [
        (json!({ "effort": "high" }), "CURSOR_API_KEY"),
        (json!({ "vmPreset": "mac" }), "CURSOR_API_KEY"),
        (json!({ "operatingSystem": "macos" }), "Linux only"),
        (json!({ "repos": [] }), "exactly one"),
        (json!({ "prompt": "가".repeat(40_000) }), "100 KiB"),
        (json!({ "model": "a b" }), "not a model"),
        (
            json!({ "repos": [{ "remoteUrl": url, "branch": "gone" }] }),
            "not on GitHub",
        ),
        (
            json!({ "repos": [{ "remoteUrl": url, "branch": "--upload-pack=x" }] }),
            "not a branch",
        ),
        (
            json!({ "repos": [{ "remoteUrl": "https://github.com/acme/none" }] }),
            "could not read",
        ),
    ] {
        let refused = lab.spawn(more).await.unwrap_err();
        assert_eq!(refused.reason, "provider_refused", "{says}");
        assert!(refused.message.contains(says), "{}", refused.message);
    }
    assert!(lab.calls().is_empty() && lab.rows().await.is_empty());
}

/// Before it had cloud commands, the program took their words for a task and ran a paid turn.
#[tokio::test]
async fn an_older_program_gets_no_cloud_command() {
    let lab = lab();
    let id = lab.spawn(json!({})).await.unwrap().id;
    lab.calls();
    lab.does("help", "echo 'Usage: grok [OPTIONS] [PROMPT]'");
    let refused = lab.spawn(json!({})).await.unwrap_err();
    assert!(refused.message.contains("Update Grok"));
    assert!(
        lab.read(&id)
            .await
            .unwrap_err()
            .message
            .contains("Update Grok")
    );
    assert!(lab.calls().is_empty() && !lab.log("paid").exists());
    assert_eq!(lab.rows().await.len(), 1);
}

#[tokio::test]
async fn a_slow_repository_starts_nothing_and_leaves_no_row() {
    let lab = lab_with(|_| {}, Duration::from_secs(3));
    std::fs::write(lab.log("slow-git"), "").unwrap();
    let refused = lab.spawn(json!({})).await.unwrap_err();
    assert_eq!(refused.reason, "provider_refused");
    assert!(
        refused.message.contains("nothing was started"),
        "{}",
        refused.message
    );
    assert!(lab.calls().is_empty() && lab.rows().await.is_empty());
}

#[tokio::test]
async fn an_agent_is_known_while_the_program_still_runs() {
    let lab = lab();
    let waits = "while [ ! -e \"$log/go\" ]; do sleep 0.05; done";
    lab.does("send", &format!("echo 'Cloud agent started: https://cursor.com/agents/{ID}'; {waits}; touch \"$log/gone\""));
    let started = lab.spawn(json!({})).await.unwrap();
    assert_eq!(started.session_id.as_deref(), Some(ID));
    assert_eq!(started.title.as_deref(), Some("Named by Grok"));
    assert!(!lab.log("gone").exists());
    // The program is not cut off.
    lab.kit.note("go");
    lab.kit.noted("gone").await;
}

/// A start is paid for, so what came of it is written although nobody waits any more.
#[tokio::test]
async fn the_row_of_a_request_that_ended_first_gets_its_outcome() {
    let waits = "touch \"$log/sent\"; while [ ! -e \"$log/go\" ]; do sleep 0.05; done";
    let sign_in = "echo 'Error: Not logged in. Run `grok login`.' >&2; exit 1";
    for (answer, lifecycle, id) in [
        (
            format!("echo '{{\"id\":\"{ID}\"}}'"),
            Lifecycle::Booting,
            Some(ID),
        ),
        (sign_in.to_owned(), Lifecycle::Failed, None),
        ("exit 3".to_owned(), Lifecycle::Unconfirmed, None),
    ] {
        let lab = lab();
        lab.does("send", &format!("{waits}; {answer}"));
        tokio::select! {
            other = lab.spawn(json!({})) => panic!("{other:?}"),
            () = lab.kit.noted("sent") => {}
        }
        let row = lab.rows().await.remove(0);
        assert_eq!(
            (row.lifecycle, row.session_id),
            (Lifecycle::Unconfirmed, None)
        );
        lab.kit.note("go");
        let limit = tokio::time::Instant::now() + SLOW;
        let row = loop {
            let row = lab.rows().await.remove(0);
            if row.message.is_some() || row.lifecycle == lifecycle && row.session_id.is_some() {
                break row;
            }
            // discipline-allow: test-wall-clock bounded poll of a condition
            assert!(tokio::time::Instant::now() < limit, "{row:?}");
            // discipline-allow: test-fixed-sleep bounded poll of a condition
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(row.lifecycle, lifecycle, "{answer}");
        assert_eq!(row.session_id.as_deref(), id, "{answer}");
    }
}

#[tokio::test]
async fn an_answer_that_is_not_clear_keeps_the_row() {
    let lab = lab();
    // Grok lists the agent, so it started.
    let doubt = format!("echo 'The cloud agent may have started as {ID}' >&2; exit 1");
    lab.does("send", &doubt);
    assert_eq!(
        lab.spawn(json!({})).await.unwrap().lifecycle,
        Lifecycle::Booting
    );
    lab.does("get", "echo 'Cloud agent not found: x' >&2; exit 1");
    for (send, id) in [
        (doubt.as_str(), Some(ID)),
        ("echo done", None),
        ("echo 'error sending request' >&2; exit 1", None),
        ("exit 0", None),
    ] {
        lab.does("send", send);
        let unknown = lab.spawn(json!({})).await.unwrap_err();
        assert_eq!(unknown.reason, "unknown_outcome", "{send}");
        let row = lab.rows().await.remove(0);
        assert_eq!(row.lifecycle, Lifecycle::Unconfirmed, "{send}");
        assert_eq!(row.session_id.as_deref(), id, "{send}");
    }
    assert_eq!(lab.rows().await.len(), 5);
    // Its own words that nothing started.
    lab.does(
        "send",
        "echo 'Error: Not logged in. Run `grok login`.' >&2; exit 1",
    );
    let refused = lab.spawn(json!({})).await.unwrap_err();
    assert_eq!(refused.reason, "access_refused");
    assert_eq!(lab.rows().await.len(), 5);
}

fn says(role: &str, text: &str) -> String {
    let line =
        json!({ "role": role, "message": { "content": [{ "type": "text", "text": text }] } });
    format!("cat <<'END'\n{line}\nEND")
}

#[tokio::test]
async fn a_read_brings_the_state_and_the_last_message_once() {
    let lab = lab();
    let id = lab.spawn(json!({ "title": "Mine" })).await.unwrap().id;
    lab.calls();
    lab.agent(&json!({ "status": "FINISHED", "branchName": "cursor/fix", "prUrl": "https://github.com/acme/app/pull/7", "updatedAtMs": 5 }));
    lab.does(
        "transcript",
        &says(
            "assistant",
            "Done. Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123456789",
        ),
    );
    let read = lab.read(&id).await.unwrap();
    assert_eq!(read.lifecycle, Lifecycle::PrReady);
    assert_eq!(read.branch.as_deref(), Some("cursor/fix"));
    assert!(read.pull_request_url.unwrap().ends_with("/pull/7"));
    assert_eq!(read.title.as_deref(), Some("Mine"));
    let message = read.message.unwrap();
    assert!(message.starts_with("Done."), "{message}");
    let file = std::fs::read_to_string(lab.kit.dir.path().join("cloud/sessions.json")).unwrap();
    assert!(!message.contains("abcdefghijklm") && !file.contains("abcdefghijklm"));
    assert_eq!(lab.calls(), ["get", "transcript"]);
    // Nothing changed at Grok.
    assert_eq!(lab.read(&id).await.unwrap().message, Some(message));
    assert_eq!(lab.calls(), ["get"]);
    // An answer about another agent, one this account does not list, or a lost sign-in changes nothing.
    lab.agent(&json!({ "bcId": "bc-99999999", "status": "ERROR" }));
    assert_eq!(
        lab.read(&id).await.unwrap_err().reason,
        "provider_unreachable"
    );
    lab.does("get", "echo 'Cloud agent not found: x' >&2; exit 1");
    assert_eq!(lab.read(&id).await.unwrap_err().reason, "provider_refused");
    lab.does(
        "get",
        "echo 'Error: Not logged in. Run `grok login`.' >&2; exit 1",
    );
    assert_eq!(lab.read(&id).await.unwrap_err().reason, "access_refused");
    assert_eq!(lab.rows().await[0].lifecycle, Lifecycle::PrReady);
}

#[tokio::test]
async fn a_transcript_that_stalls_does_not_hold_the_state() {
    let lab = lab_with(
        |program| program.transcript = Duration::from_secs(1),
        SLOW * 3,
    );
    let id = lab.spawn(json!({})).await.unwrap().id;
    lab.agent(&json!({ "status": "FINISHED", "updatedAtMs": 5 }));
    lab.does("transcript", "exec sleep 600");
    let before = std::time::Instant::now();
    let read = lab.read(&id).await.unwrap();
    // Half of the request would be 90 seconds.
    assert!(before.elapsed() < SLOW);
    assert_eq!(read.lifecycle, Lifecycle::Sleeping);
    assert!(read.message.unwrap().contains("on the session's page"));
    // It is asked again only when the agent changed.
    lab.calls();
    lab.read(&id).await.unwrap();
    assert_eq!(lab.calls(), ["get"]);
}

#[tokio::test]
async fn a_message_or_a_stop_is_refused_with_what_to_do() {
    let lab = lab();
    let id = lab.spawn(json!({})).await.unwrap().id;
    for status in ["RUNNING", "FINISHED"] {
        lab.agent(&json!({ "status": status, "updatedAtMs": status.len() }));
        lab.read(&id).await.unwrap();
        lab.calls();
        for control in [
            json!({ "kind": "stop" }),
            json!({ "kind": "send", "text": "hi", "allowWake": true }),
        ] {
            let refused = lab
                .session(json!({ "kind": "control", "id": id, "control": control }))
                .await
                .unwrap_err();
            assert_eq!(refused.reason, "not_supported", "{control}");
            assert!(refused.message.contains(KEY) && refused.message.contains("page"));
        }
        assert!(lab.calls().is_empty());
    }
    eventually("the program left", || lab.kit.log("paid").is_empty()).await;
}

#[tokio::test]
async fn a_refused_message_waits_for_no_other_step() {
    let lab = lab();
    let waits = "touch \"$log/sent\"; while [ ! -e \"$log/go\" ]; do sleep 0.05; done";
    lab.does("send", &format!("{waits}; echo '{{\"id\":\"{ID}\"}}'"));
    let start = lab.spawn(json!({}));
    let message = async {
        lab.kit.noted("sent").await;
        let id = lab.rows().await.remove(0).id;
        let control = json!({ "kind": "send", "text": "hi", "allowWake": true });
        let refused = lab.session(json!({ "kind": "control", "id": id, "control": control }));
        let refused = refused.await.unwrap_err();
        lab.kit.note("go");
        refused
    };
    let (started, refused) = tokio::join!(start, message);
    assert_eq!(
        (refused.reason.as_str(), refused.retryable),
        ("not_supported", false)
    );
    assert_eq!(started.unwrap().session_id.as_deref(), Some(ID));
}
