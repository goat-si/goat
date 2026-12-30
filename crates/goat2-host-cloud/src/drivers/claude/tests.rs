use goat2_contracts::{
    CloudAgentLifecycle as L, CloudAgentModel, CloudAgentProviderIdKnown as Provider,
};
use serde_json::{Value, json};

use super::super::KnownModels;
use super::super::shared::testkit::{Kit, PUBLIC, SLOW, input, repo, row};
use super::*;

const ID: &str = "session_01HJKLMNOPQRSTUVWXYZ";
const ACCOUNT: &str = "claude-work";
/// Notes how it was called and wants a terminal as the real one does.
const NOTES: &str = r#"echo run >> "$log/runs"
printf '%s\n' "$@" > "$log/args"
printf '%s' "$CLAUDE_CONFIG_DIR" > "$log/home"
cp .git/config "$log/config" 2>/dev/null; ls -A > "$log/files"
terminal() { [ -t 0 ] && [ -t 1 ] || { echo 'Error: --cloud requires an interactive terminal.'; exit 1; }; }
forever() { while :; do sleep 0.02; done; }
"#;
/// Asks for trust with "no" chosen, and goes on only after one step down and the enter key. As the real one it drops keys
/// that come while it still draws.
const TRUST: &str = r#"terminal; stty -icanon -echo -icrnl min 1
draws() { sleep 0.1; stty min 0 time 0; cat > /dev/null; stty min 1; }
printf '\033[2J\033[1GTrust\033[7Gthis\033[12Gfolder?\r\n %s\r\n \342\235\257 No, exit\r\n   Yes, I trust this folder\r\n' "$PWD"
draws
key=$(dd bs=1 count=3 2>/dev/null | od -An -tx1 | tr -d ' \n'); [ "$key" = 1b5b42 ] || exit 3
printf '\033[1G\342\235\257'
draws
key=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \n'); [ "$key" = 0d ] || exit 4
echo yes > "$log/trusted"
"#;

fn page() -> String {
    format!("printf '\\033[32mhttps://claude.ai/code/{ID}\\033[0m\\r\\n'; forever")
}

struct Lab {
    kit: Kit,
    base: tempfile::TempDir,
}

fn lab(does: &str) -> Lab {
    let body = format!("{NOTES}{does}");
    Lab {
        kit: Kit::with_program("claudeAgent", ACCOUNT, &json!({}), &body),
        base: tempfile::tempdir().unwrap(),
    }
}

impl Lab {
    fn call(&self, wake: CloudWakePolicy, seconds: u64) -> DriverCall<'_> {
        let time = Duration::from_secs(seconds);
        self.kit.call_for(Provider::Claude, ACCOUNT, wake, time)
    }
    async fn spawn_for(&self, seconds: u64, extra: Value) -> Result<SessionUpdate, DriverError> {
        let tools = self.kit.tools(PUBLIC, "exit 1");
        let call = self.call(CloudWakePolicy::AllowWake, seconds);
        let input = input("claudeCloud", &extra);
        spawn_with(&tools, self.base.path(), &call, &input, &[repo(None)]).await
    }
    async fn spawn(&self, extra: Value) -> Result<SessionUpdate, DriverError> {
        self.spawn_for(SLOW.as_secs(), extra).await
    }
    async fn control(
        &self,
        wake: CloudWakePolicy,
        control: Value,
    ) -> Result<SessionUpdate, DriverError> {
        let known = row(ACCOUNT, ID, &L::Unknown("not_reported".into()), None);
        let control = serde_json::from_value(control).unwrap();
        ClaudeCloud
            .control(&self.call(wake, SLOW.as_secs()), &known, &control)
            .await
    }
    async fn send(&self) -> Result<SessionUpdate, DriverError> {
        let message = json!({ "kind": "send", "text": "And this", "allowWake": true });
        self.control(CloudWakePolicy::AllowWake, message).await
    }
    fn runs(&self) -> usize {
        self.kit.log("runs").lines().count()
    }
}

#[test]
fn another_claude_session_or_sign_in_is_not_inherited() {
    for name in [
        "CLAUDECODE",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "CCR_FORCE_BUNDLE",
    ] {
        assert!(foreign(name), "{name}");
    }
    assert!(!foreign("CLAUDE_CONFIG_DIR") && !foreign("HTTPS_PROXY"));
}

fn refused(result: Result<SessionUpdate, DriverError>) -> String {
    match result {
        Err(DriverError::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

fn unknown_outcome(result: &Result<SessionUpdate, DriverError>) -> bool {
    matches!(result, Err(DriverError::Unconfirmed(_)))
}

#[tokio::test]
async fn a_start_trusts_goats_empty_folder_and_answers_with_the_session() {
    let lab = lab(&format!("{TRUST}{}", page()));
    let extra = json!({ "prompt": "-n Fix it", "model": "haiku", "effort": "low" });
    let started = lab.spawn(extra).await.unwrap();
    assert_eq!(started.session_id.as_deref(), Some(ID));
    // Claude says nothing about it, so no state is claimed.
    assert_eq!(started.lifecycle, Some(L::Unknown("not_reported".into())));
    assert_eq!(lab.kit.log("trusted"), "yes\n");
    let args = lab.kit.log("args");
    let expected = [
        "--cloud=-n Fix it",
        "--forward-home-settings=false",
        "--model=haiku",
        "--effort=low",
    ];
    assert_eq!(args.lines().collect::<Vec<_>>(), expected);
    assert_eq!(lab.kit.log("files"), ".git\n");
    assert!(
        lab.kit
            .log("config")
            .contains("url = https://github.com/acme/app.git")
    );
    let own = lab.kit.dir.path().canonicalize().unwrap();
    let home = std::path::PathBuf::from(lab.kit.log("home"));
    assert!(home.canonicalize().unwrap().starts_with(own));

    // The next start uses the same folder, so the account trusts one folder and no more.
    lab.spawn(json!({})).await.unwrap();
    let folders = std::fs::read_dir(lab.base.path()).unwrap();
    let folders = folders.filter(|entry| entry.as_ref().unwrap().path().is_dir());
    assert_eq!(folders.count(), 1);
}

fn model(id: &str, efforts: &[&str]) -> CloudAgentModel {
    CloudAgentModel {
        id: id.into(),
        label: None,
        efforts: efforts.iter().map(|effort| (*effort).to_owned()).collect(),
    }
}

#[test]
fn models_and_their_effort_levels_are_offered_before_and_after_the_account_is_known() {
    let models = ClaudeCloud.capabilities().unwrap().models;
    let efforts = |id: &str| {
        let found = models.iter().find(|model| model.id == id);
        found
            .unwrap_or_else(|| panic!("{id} is missing"))
            .efforts
            .clone()
    };
    assert_eq!(
        efforts("claude-opus-5-6"),
        ["low", "medium", "high", "xhigh", "max"]
    );
    assert_eq!(efforts("claude-opus-4-6"), ["low", "medium", "high", "max"]);
    assert_eq!(efforts("claude-haiku-4-5"), [""; 0]);

    // The account's own list wins. What the flag does not take is left out, also from there.
    let known = KnownModels {
        cloud: Vec::new(),
        program: vec![model(
            "claude-next",
            &["default", "low", "ultracode", "max"],
        )],
    };
    let own = ClaudeCloud.models_of(None, known);
    assert_eq!(own, [model("claude-next", &["low", "max"])]);
    assert_eq!(ClaudeCloud.models_of(None, KnownModels::default()), []);
}

#[tokio::test]
async fn an_effort_is_sent_as_the_program_takes_it_for_the_model() {
    let lab = lab(&format!("terminal; {}", page()));
    let sent = async |extra: Value| {
        lab.spawn(extra).await.unwrap();
        let args = lab.kit.log("args");
        args.lines().skip(2).map(str::to_owned).collect::<Vec<_>>()
    };
    // The bundled catalog knows that Sonnet 4.6 runs Max as high, while Opus 4.7 takes Extra High natively.
    let mapped = sent(json!({ "model": "claude-sonnet-4-6", "effort": "max" })).await;
    assert_eq!(mapped, ["--model=claude-sonnet-4-6", "--effort=high"]);
    let native = sent(json!({ "model": "claude-opus-4-7", "effort": "xhigh" })).await;
    assert_eq!(native, ["--model=claude-opus-4-7", "--effort=xhigh"]);
    let alone = sent(json!({ "effort": " high " })).await;
    assert_eq!(alone, ["--effort=high"]);

    let runs = lab.runs();
    for effort in [
        "a b",
        "--print",
        "HIGH",
        "ultrathink",
        "ultracode",
        "default",
    ] {
        let why = refused(lab.spawn(json!({ "effort": effort })).await);
        assert!(why.contains("low, medium, high, xhigh, max"), "{why}");
    }
    assert_eq!(lab.runs(), runs);
}

#[tokio::test]
async fn known_reasons_are_told_and_nothing_is_clicked_away() {
    let cases = [
        (
            "terminal; echo 'Error: Cloud sessions need a claude.ai sign-in. Run it'; exit 1",
            "not signed in",
        ),
        (
            "terminal; echo \"Let's get started. Choose the text style that looks best\"; forever",
            "never set up",
        ),
        (
            "terminal; echo \"error: unknown option '--forward-home-settings=false'\"; exit 1",
            "Update it",
        ),
    ];
    for (does, told) in cases {
        let why = refused(lab(does).spawn(json!({})).await);
        assert!(why.contains(told), "{why}");
    }
}

/// A session may have started, so the person is sent to look and not told that nothing happened.
#[tokio::test]
async fn anything_else_is_an_unknown_outcome() {
    let quiet = lab("terminal; forever");
    let (silent, ()) = tokio::join!(quiet.spawn_for(20, json!({})), quiet.kit.noted("runs"));
    assert!(unknown_outcome(&silent), "{silent:?}");
    assert_eq!(quiet.runs(), 1);
    let gone = lab("terminal; echo 'Error: something new'; exit 1")
        .spawn(json!({}))
        .await;
    assert!(unknown_outcome(&gone), "{gone:?}");
    // The program shows the task, which names an error and somebody's session.
    let task = "Explain Error: Cloud sessions need a claude.ai sign-in at https://claude.ai/code/session_09ZZZZZZZZZZ now";
    let echo = lab(&format!("terminal; echo '> {task}'; exit 1"));
    let answer = echo.spawn(json!({ "prompt": task })).await;
    assert!(unknown_outcome(&answer), "{answer:?}");
}

#[tokio::test]
async fn one_start_at_a_time_uses_the_folder() {
    let lab = lab(&format!("terminal; {}", page()));
    let (_, home) = claude(
        &lab.call(CloudWakePolicy::AllowWake, 20).target,
        &[],
        Path::new("/"),
    )
    .unwrap();
    let held = start::Folder::hold(lab.base.path(), &home).await.unwrap();
    assert!(refused(lab.spawn(json!({})).await).contains("Another Claude"));
    assert_eq!(lab.runs(), 0);
    // A link in the folder's place is replaced and what it points to is left alone.
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("mine"), "x").unwrap();
    std::os::unix::fs::symlink(other.path(), held.path()).unwrap();
    drop(held);
    lab.spawn(json!({})).await.unwrap();
    assert!(other.path().join("mine").exists() && !other.path().join(".git").exists());
}

#[tokio::test]
async fn a_task_that_means_something_else_is_refused() {
    let lab = lab(&format!("terminal; {}", page()));
    let long = "가".repeat(40_000);
    for task in [
        ID,
        "cse_ABCdef12345",
        "https://claude.ai/code/session_01HJKLMNOP",
        &long,
    ] {
        refused(lab.spawn(json!({ "prompt": task })).await);
    }
    refused(lab.spawn(json!({ "vmPreset": "big" })).await);
    assert_eq!(lab.runs(), 0);
}

#[tokio::test]
async fn a_message_is_queued_over_the_standard_input() {
    let lab = lab(&format!(
        "cat > \"$log/input\"; echo '{{\"ok\":true,\"session_id\":\"{ID}\",\"url\":\"x\"}}'"
    ));
    let sent = lab.send().await.unwrap();
    assert_eq!(sent.lifecycle, Some(L::Unknown("not_reported".into())));
    let args = lab.kit.log("args");
    let cloud = format!("--cloud={ID}");
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        ["-p", &cloud, "--output-format=json"]
    );
    assert_eq!(lab.kit.log("input"), "And this");
}

#[tokio::test]
async fn a_message_that_fails_is_told_in_goats_own_words() {
    let says = |error: &str| {
        lab(&format!(
            "cat > /dev/null; echo '{{\"ok\":false,\"session_id\":\"x\",\"error\":\"{error} /Users/someone\"}}'; exit 1"
        ))
    };
    let signed_out = says("Cloud sessions need a claude.ai sign-in.")
        .send()
        .await;
    assert!(matches!(signed_out, Err(DriverError::AccessRefused(_))));
    for (error, told) in [
        (
            "cloud session x is archived and cannot accept new messages",
            "archived",
        ),
        ("Session not found: x", "cannot reach"),
    ] {
        let why = refused(says(error).send().await);
        assert!(why.contains(told) && !why.contains("someone"), "{why}");
    }
    // It may have been sent before the connection was lost.
    let lost = says("socket hang up").send().await;
    assert!(unknown_outcome(&lost), "{lost:?}");
    for does in [
        "exit 0",
        "echo oops >&2; exit 1",
        // Words of a known reason in a warning say nothing about the message.
        "echo 'warning: policy file not found, sign-in cached' >&2; echo 'socket hang up' >&2; exit 1",
    ] {
        let silent = lab(&format!("cat > /dev/null; {does}")).send().await;
        assert!(unknown_outcome(&silent), "{does}: {silent:?}");
    }
    let forbidden = says("Cloud sessions are disabled by your organization'\\''s policy. Contact")
        .send()
        .await;
    assert!(refused(forbidden).contains("organization"));
    let old = lab("cat > /dev/null; echo \"error: unknown option '--cloud=x'\" >&2; exit 1");
    assert!(refused(old.send().await).contains("Update it"));
}

#[tokio::test]
async fn a_forbidden_account_and_a_quiet_step_start_no_program() {
    let lab = lab(&format!("terminal; {}", page()));
    let quiet = json!({ "kind": "send", "text": "Hi" });
    let answer = lab.control(CloudWakePolicy::ReadOnlyCached, quiet).await;
    assert_eq!(answer, Err(DriverError::WouldWake));
    lab.kit.forbid();
    assert!(refused(lab.spawn(json!({})).await).contains("not allowed"));
    assert!(refused(lab.send().await).contains("not allowed"));

    let known = row(ACCOUNT, ID, &L::Unknown("not_reported".into()), None);
    let call = lab.call(CloudWakePolicy::ReadOnlyCached, 20);
    let read = ClaudeCloud.read_session(&call, &known).await.unwrap();
    assert_eq!(read.lifecycle, Some(L::Unknown("not_reported".into())));
    // There is no command for it, which is not the account's fault.
    let stop = lab
        .control(CloudWakePolicy::ReadOnlyCached, json!({ "kind": "stop" }))
        .await;
    assert!(refused(stop).contains("Stop it on its page"));
    assert_eq!(lab.runs(), 0);
}
