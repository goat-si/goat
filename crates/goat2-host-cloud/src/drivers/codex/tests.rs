use goat2_contracts::{
    CloudAgentLifecycle as L, CloudAgentModel, CloudAgentProviderIdKnown as Provider,
};
use serde_json::{Value, json};

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{CloudAgentResult, CloudAgentSessionState, CloudAgentTimelineEntry};
use goat2_host_ports::cloud::{CloudCall, CloudRuntimePort};

use super::super::shared::testkit::{
    Kit, NEEDS_SIGN_IN, PUBLIC, SLOW, eventually, input, repo, row,
};
use super::*;
use crate::cloud::CloudRuntimeDispatch;

/// Notes how it was called, then does what the test says. T is the session's id.
const NOTES: &str = r#"echo run >> "$log/runs"
printf '%s\n' "$@" > "$log/args"
printf '%s' "$CODEX_HOME" > "$log/home"
cp .git/config "$log/config" 2>/dev/null
cat > "$log/input"
started() { echo "{\"type\":\"thread.started\",\"thread_id\":\"$T\"}"; }
works() { echo '{"type":"turn.started"}'; }
says() { echo "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"$1\"}}"; }
forever() { while :; do sleep 0.02; done; }"#;

struct Lab {
    kit: Kit,
    account: String,
    session: String,
    _shared: tempfile::TempDir,
}

fn lab_with(config: &Value, does: &str) -> Lab {
    let session = uuid::Uuid::new_v4().to_string();
    // One table holds the turns of every test, so accounts are never shared.
    let account = format!("codex-{}", &session[..8]);
    let body = format!("T={session}\n{NOTES}\n{does}");
    // A private home links to the shared one, so the shared one is never this machine's.
    let shared = tempfile::tempdir().unwrap();
    let mut config = config.clone();
    if config["homePath"].is_null() {
        config["homePath"] = json!(shared.path());
    }
    Lab {
        kit: Kit::with_program("codex", &account, &config, &body),
        account,
        session,
        _shared: shared,
    }
}

fn lab(does: &str) -> Lab {
    lab_with(&json!({}), does)
}

impl Lab {
    fn call(&self, wake: CloudWakePolicy) -> DriverCall<'_> {
        self.kit
            .call_for(Provider::Codex, &self.account, wake, SLOW)
    }
    async fn spawn(&self, extra: Value) -> Result<SessionUpdate, DriverError> {
        let tools = self.kit.tools(PUBLIC, "exit 1");
        let call = self.call(CloudWakePolicy::AllowWake);
        spawn_with(&tools, &call, &input("codexCloud", &extra), &[repo(None)]).await
    }
    fn row(&self, lifecycle: &L) -> SessionRow {
        row(&self.account, &self.session, lifecycle, Some(READ_ONLY))
    }
    async fn read(&self, lifecycle: &L) -> Result<SessionUpdate, DriverError> {
        let call = self.call(CloudWakePolicy::ReadOnlyCached);
        CodexCloud.read_session(&call, &self.row(lifecycle)).await
    }
    async fn control(
        &self,
        wake: CloudWakePolicy,
        control: Value,
    ) -> Result<SessionUpdate, DriverError> {
        let control = serde_json::from_value(control).unwrap();
        let known = self.row(&L::Sleeping);
        CodexCloud.control(&self.call(wake), &known, &control).await
    }
    async fn send(&self) -> Result<SessionUpdate, DriverError> {
        let message = json!({ "kind": "send", "text": "And this", "allowWake": true });
        self.control(CloudWakePolicy::AllowWake, message).await
    }
    /// A stop answers with an error, and a read does not claim to know the state.
    async fn not_stopped(&self, case: &str) {
        let stopped = self.stop().await;
        assert!(stopped.is_err(), "{case}: {stopped:?}");
        let read = self.read(&L::Sleeping).await.unwrap();
        assert_eq!(
            read.lifecycle,
            Some(L::Unknown("not_reported".into())),
            "{case}"
        );
    }
    async fn stop(&self) -> Result<SessionUpdate, DriverError> {
        self.stop_from(&L::Sleeping).await
    }
    async fn stop_from(&self, stored: &L) -> Result<SessionUpdate, DriverError> {
        let stop = serde_json::from_value(json!({ "kind": "stop" })).unwrap();
        let call = self.call(CloudWakePolicy::ReadOnlyCached);
        CodexCloud.control(&call, &self.row(stored), &stop).await
    }
    fn runs(&self) -> usize {
        self.kit.log("runs").lines().count()
    }
    async fn ended(&self) -> SessionUpdate {
        let turn = follow::turn(&self.account, &self.session).unwrap();
        eventually("the turn's end", || turn.now().end.is_some()).await;
        self.read(&L::Running).await.unwrap()
    }
}

#[test]
fn nothing_of_an_enclosing_session_reaches_a_program() {
    let mut command = shared_cli::command("/bin/true".as_ref(), &[], "/".as_ref());
    shared_cli::forget(&mut command, |name| name == "PATH");
    let removed = |name: &str| command.get_envs().any(|set| set == (name.as_ref(), None));
    for name in [
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "GEMINI_API_KEY",
        "GOAT2_DATA_DIR",
        "PATH",
    ] {
        assert!(removed(name), "{name}");
    }
}

fn refused(result: Result<SessionUpdate, DriverError>) -> String {
    match result {
        Err(DriverError::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

#[tokio::test]
async fn a_start_answers_with_the_session_and_is_followed_to_its_end() {
    let lab = lab(
        r#"started; works; while [ ! -e "$log/go" ]; do sleep 0.02; done
says 'All done'; echo '{"type":"turn.completed"}'"#,
    );
    let started = lab.spawn(json!({ "model": "gpt-6-luna" })).await.unwrap();
    assert_eq!(started.session_id.as_deref(), Some(&*lab.session));
    assert_eq!(started.lifecycle, Some(L::Running));
    assert_eq!(started.message.as_deref(), Some(READ_ONLY_NOTE));
    assert!(started.is_note);
    let args = lab.kit.log("args");
    let expected = [
        "exec",
        "--cloud",
        "--json",
        "--skip-git-repo-check",
        "--model=gpt-6-luna",
        "-",
    ];
    assert_eq!(args.lines().collect::<Vec<_>>(), expected);
    assert_eq!(lab.kit.log("input"), "Fix it");
    assert!(
        lab.kit
            .log("config")
            .contains("url = https://github.com/acme/app.git")
    );

    assert_eq!(
        lab.read(&L::Running).await.unwrap().lifecycle,
        Some(L::Running)
    );
    lab.kit.note("go");
    let ended = lab.ended().await;
    assert_eq!(ended.lifecycle, Some(L::Sleeping));
    assert_eq!(ended.message.as_deref(), Some("All done"));
    assert!(!ended.is_note);
    // Reading asked the followed program and started none.
    assert_eq!(lab.runs(), 1);
}

#[test]
fn models_and_their_effort_levels_are_offered_before_and_after_the_account_is_known() {
    let models = CodexCloud.capabilities().unwrap().models;
    let efforts = |id: &str| {
        let found = models.iter().find(|model| model.id == id);
        found
            .unwrap_or_else(|| panic!("{id} is missing"))
            .efforts
            .clone()
    };
    assert_eq!(
        efforts("gpt-6.3-astra"),
        ["low", "medium", "high", "xhigh", "max", "ultra"]
    );
    assert_eq!(
        efforts("gpt-6-luna"),
        ["low", "medium", "high", "xhigh", "max"]
    );

    let model = |efforts: &[&str]| CloudAgentModel {
        id: "gpt-next".into(),
        label: None,
        efforts: efforts.iter().map(|effort| (*effort).to_owned()).collect(),
    };
    let known = KnownModels {
        cloud: Vec::new(),
        program: vec![model(&["minimal", "high", "persistent", "someday"])],
    };
    // The account's own list wins, with the levels the program takes for its cloud.
    assert_eq!(
        CodexCloud.models_of(None, known),
        [model(&["minimal", "high"])]
    );
    assert_eq!(CodexCloud.models_of(None, KnownModels::default()), []);
}

#[tokio::test]
async fn a_model_and_an_effort_are_passed_on_as_one_argument_each() {
    let does = "started; works; echo '{\"type\":\"turn.completed\"}'";
    for (extra, expected) in [
        (
            json!({ "model": "gpt-6-luna", "effort": "xhigh", "vmPreset": "env_1" }),
            vec!["--model=gpt-6-luna", "--effort=xhigh", "--env=env_1", "-"],
        ),
        (json!({ "effort": "none" }), vec!["--effort=none", "-"]),
    ] {
        let lab = lab(does);
        lab.spawn(extra).await.unwrap();
        let args = lab.kit.log("args");
        assert_eq!(args.lines().skip(4).collect::<Vec<_>>(), expected);
    }
}

/// The contract turns blank text and control characters down already. The driver does not rely on it.
#[test]
fn only_whole_words_count_as_an_effort_or_a_model() {
    let mut start = input("codexCloud", &json!({}));
    let mut read = |effort: Option<&str>| {
        start.effort = effort.map(str::to_owned);
        effort_of(&start, &EFFORTS)
    };
    assert_eq!(read(None), Ok(None));
    assert_eq!(read(Some(" high ")), Ok(Some("high".to_owned())));
    for effort in [
        "",
        " ",
        "high\n--full-auto",
        "high low",
        "high\0",
        "\"high\"",
    ] {
        let refused = read(Some(effort));
        assert!(
            matches!(refused, Err(DriverError::Refused(_))),
            "{effort:?}"
        );
    }
    start.model = Some("a\0b".into());
    assert!(matches!(model_of(&start), Err(DriverError::Refused(_))));
}

#[tokio::test]
async fn an_effort_the_program_turns_down_started_nothing() {
    let lab = lab(
        "echo 'Error: Unsupported --effort level for --cloud. Try low, medium, or high.' >&2; exit 1",
    );
    let why = refused(lab.spawn(json!({ "effort": "ultra" })).await);
    assert!(why.contains("effort"), "{why}");
}

#[tokio::test]
async fn a_saved_environment_is_passed_on() {
    let lab = lab("trap 'exit 1' INT; started; works; forever");
    let started = lab.spawn(json!({ "vmPreset": "env_abc-1" })).await.unwrap();
    assert_eq!((started.message, started.stream_position), (None, None));
    assert!(
        lab.kit
            .log("args")
            .lines()
            .any(|arg| arg == "--env=env_abc-1")
    );
    lab.stop().await.unwrap();
}

/// The account's own home as for a thread: a folder a person set, or a private one linked to it.
#[tokio::test]
async fn the_program_runs_with_the_accounts_home() {
    let does = "started; works; echo '{\"type\":\"turn.completed\"}'";
    let shared = tempfile::tempdir().unwrap();
    let own = lab_with(&json!({ "homePath": shared.path() }), does);
    own.spawn(json!({})).await.unwrap();
    let private = own.kit.dir.path().canonicalize().unwrap();
    let home = std::path::PathBuf::from(own.kit.log("home"));
    assert!(home.canonicalize().unwrap().starts_with(private));

    let body = format!("T={}\n{NOTES}\n{does}", uuid::Uuid::new_v4());
    let default = Kit::with_program(
        "codex",
        "codex",
        &json!({ "homePath": shared.path() }),
        &body,
    );
    let time = SLOW;
    let call = default.call_for(Provider::Codex, "codex", CloudWakePolicy::AllowWake, time);
    let tools = default.tools(PUBLIC, "exit 1");
    let input = input("codexCloud", &json!({}));
    let start = spawn_with(&tools, &call, &input, &[repo(None)]).await;
    start.unwrap();
    assert_eq!(default.log("home"), shared.path().to_string_lossy());
}

#[tokio::test]
async fn a_stop_interrupts_the_program_and_a_message_goes_on() {
    let lab = lab(r#"trap 'echo x >> "$log/interrupts"; exit 1' INT; started; works; forever"#);
    lab.spawn(json!({})).await.unwrap();
    let stopped = lab.stop().await.unwrap();
    assert_eq!(stopped.lifecycle, Some(L::Sleeping));
    assert_eq!(lab.kit.log("interrupts").lines().count(), 1);

    let sent = lab.send().await.unwrap();
    assert_eq!(sent.lifecycle, Some(L::Running));
    let args = lab.kit.log("args");
    let expected = [
        "exec",
        "resume",
        "--cloud",
        "--json",
        "--skip-git-repo-check",
        &lab.session,
        "-",
    ];
    assert_eq!(args.lines().collect::<Vec<_>>(), expected);
    assert_eq!(lab.kit.log("input"), "And this");
    // Its turn runs, so another message has to wait and starts nothing.
    assert!(refused(lab.send().await).contains("still works"));
    assert_eq!(lab.runs(), 2);
    lab.stop().await.unwrap();
}

/// The message's turn is not known yet. A stop that looked only at the last turn would report success while the new one runs.
#[tokio::test]
async fn a_stop_while_a_message_starts_stops_that_message() {
    let lab = lab(
        r#"trap ': > "$log/interrupted"; exit 1' INT; : > "$log/ready"
while [ ! -e "$log/go" ]; do sleep 0.02; done; started; works; forever"#,
    );
    let stop = async {
        lab.kit.noted("ready").await;
        let go = async { lab.kit.note("go") };
        tokio::join!(lab.stop(), go).0
    };
    let (sent, stopped) = tokio::join!(lab.send(), stop);
    assert_eq!(stopped.unwrap().lifecycle, Some(L::Sleeping));
    lab.kit.noted("interrupted").await;
    sent.unwrap();
    // Reserved, and its program not started yet: there is nothing to interrupt, and nothing is claimed.
    let session = uuid::Uuid::new_v4().to_string();
    let _held = follow::reserve(&lab.account, &session).unwrap();
    let known = row(&lab.account, &session, &L::Sleeping, None);
    let stop = serde_json::from_value(json!({ "kind": "stop" })).unwrap();
    let call = lab.call(CloudWakePolicy::ReadOnlyCached);
    let early = CodexCloud.control(&call, &known, &stop).await;
    assert!(matches!(early, Err(DriverError::Unconfirmed(_))));
}

/// Without a connection the interrupt never reaches the provider, and the program ends with the same code.
#[tokio::test]
async fn a_program_that_fails_after_the_interrupt_was_not_stopped() {
    for says in [
        "echo 'Error: connection lost' >&2",
        "echo '{\"type\":\"error\",\"message\":\"x\"}'",
    ] {
        let lab = lab(&format!(
            "trap \"$(cat <<'E'\n{says}; exit 1\nE\n)\" INT; started; works; forever"
        ));
        lab.spawn(json!({})).await.unwrap();
        lab.not_stopped(says).await;
    }
}

/// The turn before the message is over. Its state would hide a new turn that runs and costs money.
#[tokio::test]
async fn after_a_message_with_an_unclear_end_nothing_counts_as_stopped() {
    let busy = "echo 'Error: remote thread already has an active turn' >&2; exit 1";
    for (does, is_sent) in [
        ("echo 'Error: connection lost' >&2; exit 1", true),
        ("started; kill -KILL $$", true),
        (busy, false),
    ] {
        for with_turn_before in [false, true] {
            let lab = lab(&format!(
                r#"[ -e "$log/first" ] || {{ : > "$log/first"; started; works; says Done; echo '{{"type":"turn.completed"}}'; exit; }}
{does}"#
            ));
            if with_turn_before {
                lab.spawn(json!({})).await.unwrap();
                assert_eq!(lab.ended().await.lifecycle, Some(L::Sleeping));
            } else {
                lab.kit.note("first");
            }
            let sent = lab.send().await;
            if is_sent {
                let sent = sent.unwrap();
                assert_eq!(sent.lifecycle, Some(L::Unconfirmed));
                assert_eq!(sent.message.as_deref(), Some(UNSURE));
            } else {
                assert!(refused(sent).contains("on the provider's page"));
            }
            lab.not_stopped(does).await;
        }
    }
}

/// After a restart only the stored state is left, and it may be older than the last message.
#[tokio::test]
async fn a_stop_without_a_followed_turn_claims_nothing() {
    let lab = lab("exit 1");
    for stored in [L::Sleeping, L::Running] {
        let stopped = lab.stop_from(&stored).await;
        assert!(refused(stopped).contains("stopped nothing"));
    }
    assert_eq!(lab.runs(), 0);
}

/// What the program said last is not known, so it may have been a lost connection.
#[tokio::test]
async fn an_error_output_that_does_not_end_is_no_clean_stop() {
    let lab = lab("trap 'exit 1' INT; sleep 15 > /dev/null & started; works; forever");
    lab.spawn(json!({})).await.unwrap();
    lab.not_stopped("a helper holds it").await;
}

/// A helper can hold the output open after its program is gone.
#[tokio::test]
async fn a_turn_ends_with_its_program_and_not_with_a_helper() {
    let lab = lab(r#"started; works; (sleep 30; : > "$log/helper-left") & exit 1"#);
    lab.spawn(json!({})).await.unwrap();
    assert_eq!(
        lab.ended().await.lifecycle,
        Some(L::Unknown("not_reported".into()))
    );
    let helper_left = lab.kit.dir.path().join("log").join("helper-left");
    assert!(!helper_left.exists(), "the turn ended with the helper");
}

#[tokio::test]
async fn a_long_answer_is_kept_in_part() {
    let lab = lab(
        r#"started; works; says "$(head -c 300000 /dev/zero | tr '\0' a)"; echo '{"type":"turn.completed"}'"#,
    );
    lab.spawn(json!({})).await.unwrap();
    let kept = lab.ended().await.message.unwrap().len();
    assert!((2000..100_000).contains(&kept), "{kept}");
}

/// Killing the program would leave the turn running and take away the only way to stop it.
#[tokio::test]
async fn a_program_that_ignores_the_stop_is_followed_on() {
    let lab = lab(
        r#"trap 'echo x >> "$log/interrupts"; [ -e "$log/yield" ] && exit 1' INT; started; works; forever"#,
    );
    lab.spawn(json!({})).await.unwrap();
    let turn = follow::turn(&lab.account, &lab.session).unwrap();
    let soon = tokio::time::Instant::now() + Duration::from_secs(1);
    assert_eq!(turn.stop(soon).await, None);
    assert_eq!(
        lab.read(&L::Running).await.unwrap().lifecycle,
        Some(L::Running)
    );
    lab.kit.note("yield");
    assert_eq!(lab.stop().await.unwrap().lifecycle, Some(L::Sleeping));
}

#[tokio::test]
async fn a_program_that_vanishes_says_nothing_about_its_turn() {
    for does in [
        "started; works; kill -KILL $$",
        "started; works; echo oops >&2; exit 1",
    ] {
        let lab = lab(does);
        lab.spawn(json!({})).await.unwrap();
        let ended = lab.ended().await;
        assert_eq!(
            ended.lifecycle,
            Some(L::Unknown("not_reported".into())),
            "{does}"
        );
        assert_eq!(ended.message.as_deref(), Some(NOT_FOLLOWED));
    }
    let failed = lab("started; works; echo '{\"type\":\"turn.failed\"}'; exit 1");
    failed.spawn(json!({})).await.unwrap();
    assert_eq!(failed.ended().await.lifecycle, Some(L::Failed));
}

#[tokio::test]
async fn a_start_that_fails_is_told_in_goats_own_words() {
    let of = |says: &str| {
        lab(&format!(
            "echo 'Error: {says} /Users/someone/secret' >&2; exit 1"
        ))
    };
    let known = [
        (
            "--cloud cannot enforce the local config override",
            "does not take a setting",
        ),
        ("error: unexpected argument --cloud", "Update it"),
    ];
    for (says, told) in known {
        let why = refused(of(says).spawn(json!({})).await);
        assert!(why.contains(told) && !why.contains("someone"), "{why}");
    }
    let signed_out = of("Not logged in").spawn(json!({})).await;
    assert!(matches!(signed_out, Err(DriverError::AccessRefused(_))));
    for says in [
        "gRPC failed; request outcome may be unknown",
        "something new",
    ] {
        match of(says).spawn(json!({})).await {
            Err(DriverError::Unconfirmed(why)) => assert!(!why.contains("someone"), "{why}"),
            other => panic!("{says}: {other:?}"),
        }
    }
    let busy = of("remote thread already has an active turn").send().await;
    assert!(refused(busy).contains("does not follow"));
}

/// The start's request can end before Codex answers. Nobody would know of the turn, so it is interrupted once it began.
#[tokio::test]
async fn a_start_whose_caller_left_is_interrupted() {
    let lab = lab(r#"trap ': > "$log/interrupted"; exit 1' INT
: > "$log/ready"; while [ ! -e "$log/go" ]; do sleep 0.02; done; started; works; forever"#);
    tokio::select! {
        started = lab.spawn(json!({})) => panic!("answered: {started:?}"),
        () = lab.kit.noted("ready") => {}
    }
    lab.kit.note("go");
    lab.kit.noted("interrupted").await;
}

#[tokio::test]
async fn of_two_messages_at_once_one_is_sent() {
    let lab = lab(r#"trap 'exit 1' INT; : > "$log/ready"
while [ ! -e "$log/go" ]; do sleep 0.02; done; started; works; forever"#);
    let second = async {
        lab.kit.noted("ready").await;
        let answer = lab.send().await;
        lab.kit.note("go");
        answer
    };
    let (first, second) = tokio::join!(lab.send(), second);
    assert!(refused(second).contains("still works"));
    first.unwrap();
    assert_eq!(lab.runs(), 1);
    lab.stop().await.unwrap();
}

#[tokio::test]
async fn a_forbidden_account_is_read_and_stopped_and_costs_nothing_more() {
    let lab = lab("trap 'exit 1' INT; started; works; forever");
    lab.spawn(json!({})).await.unwrap();
    lab.kit.forbid();
    assert!(refused(lab.spawn(json!({})).await).contains("not allowed"));
    assert!(refused(lab.send().await).contains("not allowed"));
    assert_eq!(
        lab.read(&L::Running).await.unwrap().lifecycle,
        Some(L::Running)
    );
    assert_eq!(lab.stop().await.unwrap().lifecycle, Some(L::Sleeping));
    assert_eq!(lab.runs(), 1);
}

#[tokio::test]
async fn nothing_starts_without_a_person_who_asks_for_it() {
    let lab = lab("started; works; forever");
    let quiet = json!({ "kind": "send", "text": "Hi" });
    let answer = lab.control(CloudWakePolicy::ReadOnlyCached, quiet).await;
    assert_eq!(answer, Err(DriverError::WouldWake));
    // A session this process never followed: a finished one keeps its state, one that ran is not known any more.
    assert_eq!(lab.read(&L::Sleeping).await, Err(DriverError::WouldWake));
    let lost = lab.read(&L::Running).await.unwrap();
    assert_eq!(lost.lifecycle, Some(L::Unknown("not_reported".into())));
    assert_eq!(lab.runs(), 0);
}

#[tokio::test]
async fn what_codex_cloud_does_not_take_is_refused_before_a_start() {
    let lab = lab("started; works; forever");
    for extra in [
        json!({ "effort": "a b" }),
        json!({ "effort": "high\"" }),
        json!({ "effort": "--full-auto" }),
        json!({ "effort": "HIGH" }),
        json!({ "effort": "persistent" }),
        json!({ "operatingSystem": "windows" }),
        json!({ "model": "a b" }),
        json!({ "vmPreset": "env 1; rm" }),
    ] {
        refused(lab.spawn(extra).await);
    }
    let call = lab.call(CloudWakePolicy::AllowWake);
    let plain = input("codexCloud", &json!({}));
    let tools = lab.kit.tools(PUBLIC, "exit 1");
    for repos in [
        vec![],
        vec![repo(None), repo(None)],
        vec![repo(Some("dev"))],
    ] {
        refused(spawn_with(&tools, &call, &plain, &repos).await);
    }
    let private = lab.kit.tools(NEEDS_SIGN_IN, "exit 1");
    refused(spawn_with(&private, &call, &plain, &[repo(Some("main"))]).await);
    assert_eq!(lab.runs(), 0);
    let raise = json!({ "kind": "raiseBudgetAndResume", "maxCostCents": 5 });
    refused(lab.control(CloudWakePolicy::AllowWake, raise).await);
}

/// The driver with the test's tools, so a start looks at no repository outside.
struct Started(Tools);

#[async_trait]
impl CloudAgentDriver for Started {
    fn provider(&self) -> Provider {
        Provider::Codex
    }
    fn credential_rule(&self) -> CloudAccountRule {
        RULE
    }
    fn capabilities(&self) -> Option<CloudAgentCapabilities> {
        CodexCloud.capabilities()
    }
    async fn spawn(
        &self,
        call: &DriverCall<'_>,
        input: &CloudAgentSpawnRequest,
        repos: &[Repository],
    ) -> Result<SessionUpdate, DriverError> {
        spawn_with(&self.0, call, input, repos).await
    }
    async fn read_session(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
    ) -> Result<SessionUpdate, DriverError> {
        CodexCloud.read_session(call, known).await
    }
    async fn control(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
        control: &CloudAgentControl,
    ) -> Result<SessionUpdate, DriverError> {
        CodexCloud.control(call, known, control).await
    }
}

impl Lab {
    fn host(&self, data: &std::path::Path) -> CloudRuntimeDispatch {
        let tools = self.kit.tools(PUBLIC, "exit 1");
        CloudRuntimeDispatch::with_drivers(data.into(), vec![Arc::new(Started(tools))])
    }
    async fn ask(
        &self,
        host: &CloudRuntimeDispatch,
        request: Value,
    ) -> Result<(CloudAgentSessionState, Vec<CloudAgentTimelineEntry>), String> {
        let call = CloudCall {
            accounts: &self.kit.providers,
            holder: None,
        };
        let request = serde_json::from_value(request).unwrap();
        match host.run(call, &request).await {
            Ok(CloudAgentResult::Session { session, timeline }) => {
                Ok((*session, timeline.unwrap_or_default()))
            }
            Ok(other) => panic!("not a session: {other:?}"),
            Err(error) => Err(error.message),
        }
    }
    fn start(&self) -> Value {
        json!({ "kind": "spawn", "input": { "providerId": "codexCloud", "providerInstanceId": self.account, "prompt": "Fix it",
            "repos": [{ "remoteUrl": "https://github.com/goat-si/goat.git" }] } })
    }
}

/// The turn goes on after the request that started it. A person can stop it all the same.
#[tokio::test]
async fn a_session_that_works_can_be_stopped_through_the_host() {
    let lab = lab("trap 'exit 1' INT; started; works; forever");
    let data = tempfile::tempdir().unwrap();
    let host = lab.host(data.path());
    let id = lab.ask(&host, lab.start()).await.unwrap().0.id;
    eventually("the turn", || {
        follow::turn(&lab.account, &lab.session).is_some_and(|turn| turn.now().works)
    })
    .await;
    let stop = json!({ "kind": "control", "id": id, "control": { "kind": "stop" } });
    let stopped = lab.ask(&host, stop).await.unwrap().0;
    assert_eq!(stopped.lifecycle, L::Sleeping);
}

/// Nobody reads the session while its turn runs and ends. A host that starts again still has the whole answer.
#[tokio::test]
async fn an_answer_is_kept_when_nobody_reads_the_session_before_the_host_ends() {
    let lab = lab(
        r#"started; works; says Looking; echo '{"type":"item.completed","item":{"type":"command_execution"}}'; says Done; echo '{"type":"turn.completed"}'"#,
    );
    let data = tempfile::tempdir().unwrap();
    let first = lab.host(data.path());
    let id = lab.ask(&first, lab.start()).await.unwrap().0.id;
    let sessions = data.path().join("cloud").join("sessions.json");
    eventually("the end on the disk", || {
        std::fs::read_to_string(&sessions).is_ok_and(|text| text.contains("sleeping"))
    })
    .await;
    drop(first);
    let again = lab.host(data.path());
    let read = json!({ "kind": "session", "id": id });
    let (session, timeline) = lab.ask(&again, read).await.unwrap();
    assert_eq!(session.lifecycle, L::Sleeping);
    assert_eq!(session.message.as_deref(), Some("Done"));
    // The start said that it can only read. The answer took the place of that note.
    assert_eq!(session.message_is_note, None);
    assert!(session.completed_at.is_some());
    let kinds: Vec<(&str, Option<&str>)> = (timeline.iter())
        .map(|entry| (entry.kind.as_str(), entry.text.as_deref()))
        .collect();
    let expected = [
        ("user_message", Some("Fix it")),
        ("agent_message", Some("Looking")),
        ("tool_summary", None),
        ("agent_message", Some("Done")),
    ];
    assert_eq!(kinds, expected);
}

/// The same through the host, from the row that it kept.
#[tokio::test]
async fn a_kept_session_with_a_lost_message_can_go_on_with_its_warning() {
    let lab = lab(r#"started; works; echo '{"type":"turn.completed"}'"#);
    let data = tempfile::tempdir().unwrap();
    let first = lab.host(data.path());
    let id = lab.ask(&first, lab.start()).await.unwrap().0.id;
    let sessions = data.path().join("cloud").join("sessions.json");
    let kept = || std::fs::read_to_string(&sessions).unwrap_or_default();
    eventually("the end on the disk", || kept().contains("sleeping")).await;
    drop(first);
    std::fs::write(&sessions, kept().replace("sleeping", "unknown")).unwrap();
    follow::forget(&lab.account, &lab.session);
    let again = lab.host(data.path());
    let look = json!({ "kind": "session", "id": id, "refresh": true });
    for _ in 0..2 {
        let session = lab.ask(&again, look.clone()).await.unwrap().0;
        assert_eq!(session.lifecycle, L::Unknown("not_reported".into()));
        assert_eq!(session.message.as_deref(), Some(UNSURE));
        assert_eq!(session.message_is_note, Some(true));
    }
}

/// A message without an answer, and then a host that started again: the session is not lost to the person, and the warning stays.
#[tokio::test]
async fn a_lost_message_can_be_looked_at_after_the_host_started_again() {
    let lab = lab("started; works; forever");
    let read = lab.read(&L::Unconfirmed).await.unwrap();
    assert_eq!(read.lifecycle, Some(L::Unknown("not_reported".into())));
    assert_eq!(
        (read.message.as_deref(), read.is_note),
        (Some(UNSURE), true)
    );
    assert_eq!(lab.runs(), 0);
}
