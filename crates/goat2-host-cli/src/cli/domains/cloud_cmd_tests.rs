use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::cli::args::{self, CliCommand};

fn parsed(line: &str) -> Result<CloudCommand, (String, String)> {
    let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    match args::parse(words) {
        Ok(parsed) => match parsed.command {
            CliCommand::Cloud(command) => Ok(command),
            other => panic!("{other:?}"),
        },
        Err(error) => Err((error.code, error.message)),
    }
}

#[test]
fn each_command_builds_its_request() {
    let control = |control: Value| json!({ "kind": "control", "id": "s-1", "control": control });
    let repo =
        "--repo https://github.com/acme/app --branch main --repo https://github.com/acme/web";
    let repos = json!([{ "remoteUrl": "https://github.com/acme/app", "branch": "main" }, { "remoteUrl": "https://github.com/acme/web" }]);
    for (line, request) in [
        (
            "cloud capabilities".to_owned(),
            json!({ "kind": "overview" }),
        ),
        ("cloud list".to_owned(), json!({ "kind": "sessions" })),
        (
            "cloud list --limit 5 --cursor c".to_owned(),
            json!({ "kind": "sessions", "limit": 5, "cursor": "c" }),
        ),
        ("cloud status".to_owned(), json!({ "kind": "sessions" })),
        (
            "cloud status s-1".to_owned(),
            json!({ "kind": "session", "id": "s-1" }),
        ),
        (
            "cloud status s-1 --refresh".to_owned(),
            json!({ "kind": "session", "id": "s-1", "refresh": true }),
        ),
        (
            format!("cloud preflight --provider devin --account d2 {repo} --alternatives"),
            json!({ "kind": "preflight", "input": { "providerId": "devinCloud", "providerInstanceId": "d2", "repos": repos, "includeAlternatives": true } }),
        ),
        (
            format!(
                "cloud start --provider devinCloud --prompt=Fix {repo} --title T --model m --effort high --vm v --os linux --max-cost-cents 500"
            ),
            json!({ "kind": "spawn", "input": { "providerId": "devinCloud", "prompt": "Fix", "repos": repos, "title": "T", "model": "m",
                "effort": "high", "vmPreset": "v", "operatingSystem": "linux", "maxCostCents": 500 } }),
        ),
        (
            "cloud sleep s-1".to_owned(),
            control(json!({ "kind": "sleep" })),
        ),
        (
            "cloud stop s-1".to_owned(),
            control(json!({ "kind": "stop" })),
        ),
        (
            "cloud wake s-1 --allow-wake".to_owned(),
            control(json!({ "kind": "wake" })),
        ),
        (
            "cloud keep-awake s-1".to_owned(),
            control(json!({ "kind": "keepAwake" })),
        ),
        (
            "cloud keep-awake s-1 --off".to_owned(),
            control(json!({ "kind": "cancelKeepAwake" })),
        ),
        (
            "cloud raise-budget s-1 --max-cost-cents 900 --allow-wake".to_owned(),
            control(json!({ "kind": "raiseBudgetAndResume", "maxCostCents": 900 })),
        ),
    ] {
        let command = parsed(&line).unwrap_or_else(|error| panic!("{line}: {error:?}"));
        assert_eq!(
            serde_json::to_value(&command.request).unwrap(),
            request,
            "{line}"
        );
    }
    let repeat = parsed("cloud stop s-1 --request-id r-1").unwrap();
    assert_eq!(repeat.request_id.as_deref(), Some("r-1"));
}

#[test]
fn wrong_arguments_are_refused() {
    for line in [
        "cloud wake s-1",
        "cloud raise-budget s-1 --max-cost-cents 5",
    ] {
        assert_eq!(parsed(line).unwrap_err().0, "would_wake", "{line}");
    }
    for line in [
        "cloud",
        "cloud other",
        "cloud capabilities s-1",
        "cloud list --allow-wake",
        "cloud list --limit 0",
        "cloud list --limit 101",
        "cloud list --request-id r",
        "cloud status --refresh",
        "cloud sleep",
        "cloud sleep s-1 s-2",
        "cloud sleep s-1 --allow-wake",
        "cloud raise-budget s-1 --allow-wake",
        "cloud raise-budget s-1 --allow-wake --max-cost-cents 0",
        "cloud preflight --provider devin",
        "cloud preflight --provider devin --branch main --repo https://github.com/acme/app",
        "cloud start --provider devin",
        "cloud start --prompt x",
        "cloud start --provider other --prompt x",
        "cloud start --provider devin --prompt x --prompt-file f",
        "cloud start --provider devin --provider grok --prompt x",
        "cloud start --provider devin --prompt",
        "cloud start --provider devin --prompt x --unknown",
    ] {
        assert_eq!(parsed(line).unwrap_err().0, "invalid_arguments", "{line}");
    }
}

/// What the scripted host does with the one step it gets.
enum Host {
    Answers(Value),
    Closes,
    StaysSilent,
}

/// Sends the command to a scripted host. Returns the output and the frame that arrived.
async fn against(host: Host, line: &str, json: bool) -> (CliOutput, Value) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let silent = matches!(host, Host::StaysSilent);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let sent = ws.next().await.unwrap().unwrap();
        let frame: Value = serde_json::from_str(sent.to_text().unwrap()).unwrap();
        match host {
            Host::Answers(mut answer) => {
                answer["type"] = json!("command_result");
                answer["reqId"] = frame["reqId"].clone();
                ws.send(Message::text(answer.to_string())).await.unwrap();
                while let Some(Ok(_)) = ws.next().await {}
            }
            Host::Closes => drop(ws),
            // Until the client gives up.
            Host::StaysSilent => while let Some(Ok(_)) = ws.next().await {},
        }
        frame
    });
    let command = parsed(line).unwrap();
    let mut client = HostClient::connect_ws_url(&url, "test-token")
        .await
        .unwrap();
    let limit = Duration::from_millis(if silent { 50 } else { 10_000 });
    let output = run(
        &mut client,
        command.request,
        command.request_id,
        limit,
        json,
    )
    .await;
    client.close().await;
    (output, server.await.unwrap())
}

fn session() -> Value {
    json!({ "ok": true, "value": { "cloudAgent": { "kind": "session", "session": { "id": "s-1", "providerId": "devinCloud",
        "providerInstanceId": "devin", "lifecycle": "booting", "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-24T00:00:00Z" } } } })
}

const START: &str = "cloud start --provider devin --prompt Fix";

#[tokio::test]
async fn a_start_prints_its_session_and_its_request_id() {
    let (output, frame) = against(Host::Answers(session()), START, true).await;
    let printed: Value = serde_json::from_str(&output.stdout).unwrap();
    assert_eq!(output.exit_code, EXIT_OK);
    assert_eq!(
        (&printed["status"], &printed["session"]["id"]),
        (&json!("ok"), &json!("s-1"))
    );
    assert_eq!(printed["requestId"], frame["clientRequestId"]);
    assert_eq!(frame["type"], "cloud_agent");
    assert!(frame.get("machine").is_none());
    let (output, _) = against(Host::Answers(session()), START, false).await;
    assert!(output.stdout.contains("Session: s-1") && output.stdout.contains("State: booting"));
}

#[tokio::test]
async fn a_write_without_an_answer_is_unknown_and_names_its_request_id() {
    for host in [|| Host::Closes, || Host::StaysSilent] {
        for line in [START, "cloud stop s-1", "cloud wake s-1 --allow-wake"] {
            let (output, frame) = against(host(), line, true).await;
            let printed: Value = serde_json::from_str(&output.stdout).unwrap();
            assert_eq!(output.exit_code, EXIT_ERROR);
            assert_eq!(printed["code"], "unknown_outcome", "{line}");
            assert_eq!(printed["requestId"], frame["clientRequestId"], "{line}");
            let (output, frame) = against(host(), line, false).await;
            let id = frame["clientRequestId"].as_str().unwrap();
            assert!(
                output.stderr.contains(&format!("--request-id {id}")),
                "{}",
                output.stderr
            );
            assert!(
                output.stderr.contains("may have happened"),
                "{}",
                output.stderr
            );
        }
    }
}

/// The random digits of an id of ours can read as a card number. With a part of it hidden nobody could ask
/// for the outcome, and the step would run twice.
#[test]
fn an_id_of_ours_is_printed_whole_and_a_given_one_without_a_credential() {
    let failure = Failure::new(UNKNOWN, "No answer", false);
    let answer: CloudAgentResult =
        serde_json::from_value(session()["value"]["cloudAgent"].clone()).unwrap();
    let printed = |output: CliOutput| -> Value { serde_json::from_str(&output.stdout).unwrap() };

    let ours = "cli-cloud-1-5c4111111111111111b0002da80e363f";
    let id = ShownId::whole(ours.to_owned());
    assert_eq!(
        printed(failed(&failure, Some(&id), true))["requestId"],
        ours
    );
    assert_eq!(
        printed(succeeded(&answer, Some(&id), true))["requestId"],
        ours
    );
    let text = failed(&failure, Some(&id), false).stderr;
    assert!(text.contains(&format!("--request-id {ours} ")), "{text}");

    // The same id given back, and one that holds a credential: the person has it, so it is only pointed at.
    let planted = format!("ghp_{}", "a1B2".repeat(9));
    for given in [ours, planted.as_str()] {
        let id = ShownId::given(given);
        let text = failed(&failure, Some(&id), false).stderr;
        assert!(
            text.contains("with the --request-id you gave asks"),
            "{text}"
        );
        let outputs = [
            text,
            failed(&failure, Some(&id), true).stdout,
            succeeded(&answer, Some(&id), true).stdout,
        ];
        assert!(outputs.iter().all(|text| !text.contains(given)));
    }
    let plain = failed(&failure, Some(&ShownId::given("r-1")), false).stderr;
    assert!(plain.contains("--request-id r-1 "), "{plain}");
}

#[tokio::test]
async fn a_read_without_an_answer_is_a_plain_error() {
    let (output, _) = against(Host::Closes, "cloud status s-1", true).await;
    let printed: Value = serde_json::from_str(&output.stdout).unwrap();
    assert_ne!(printed["code"], "unknown_outcome");
    assert!(printed.get("requestId").is_none());
    assert_eq!(output.exit_code, EXIT_ERROR);
}

#[tokio::test]
async fn an_unknown_answer_keeps_the_session_and_a_refusal_stays_a_refusal() {
    let answer = |code: &str, reason: &str| {
        Host::Answers(
            json!({ "ok": false, "error": { "code": code, "reason": reason, "message": "No answer.",
            "retryable": false, "details": { "id": "s-9" } } }),
        )
    };
    let (output, _) = against(answer("unknown_outcome", "unknown_outcome"), START, true).await;
    let printed: Value = serde_json::from_str(&output.stdout).unwrap();
    assert_eq!(
        (&printed["code"], &printed["sessionId"]),
        (&json!("unknown_outcome"), &json!("s-9"))
    );
    let (output, _) = against(answer("failed_precondition", "account_closed"), START, true).await;
    let printed: Value = serde_json::from_str(&output.stdout).unwrap();
    assert_eq!(printed["code"], "account_closed");
    assert!(
        !printed["message"]
            .as_str()
            .unwrap()
            .contains("may have happened")
    );
}

#[tokio::test]
async fn a_repeat_sends_the_given_id_and_a_credential_is_not_printed() {
    let planted = format!("ghp_{}", "a1B2".repeat(9));
    let mut answer = session();
    answer["value"]["cloudAgent"]["session"]["message"] = json!(format!("uses {planted}"));
    for json in [true, false] {
        let line = "cloud stop s-1 --request-id r-1";
        let (output, frame) = against(Host::Answers(answer.clone()), line, json).await;
        assert_eq!(frame["clientRequestId"], "r-1");
        assert!(!output.stdout.contains(&planted), "{}", output.stdout);
    }
}
#[test]
fn every_kind_of_answer_has_a_readable_form() {
    const CASES: &str =
        include_str!("../../../../goat2-client-core/tests/fixtures/cloud-agents.json");
    let cases: Value = serde_json::from_str(CASES).unwrap();
    let shown = human(&cases["overview"]);
    assert!(
        shown.contains("devinCloud  available  accounts: "),
        "{shown}"
    );
    let mut page = cases["projections"][0]["result"].clone();
    page["nextCursor"] = json!("c-2");
    let shown = human(&page);
    let rows = page["sessions"].as_array().unwrap().len();
    assert_eq!(shown.lines().count(), rows + 1, "{shown}");
    assert!(
        shown.ends_with("More: goat2 cloud list --cursor c-2"),
        "{shown}"
    );
    assert_eq!(
        human(&json!({ "kind": "sessions", "sessions": [] })),
        "No cloud sessions."
    );
    let preflight = json!({ "kind": "preflight", "preflight": { "providerId": "devinCloud", "providerInstanceId": "d1",
        "repoResults": [{ "repository": "github.com/acme/app", "access": "missing", "actionUrl": "https://example.com/fix" }],
        "suggestedAlternatives": [{ "providerInstanceId": "d2", "coversAll": true }, { "providerInstanceId": "d3", "coversAll": false }] } });
    assert_eq!(
        human(&preflight),
        "devinCloud  account d1\n  github.com/acme/app  missing  https://example.com/fix\n  account d2 reaches every repository"
    );
}

/// A file that cannot be used stops the command before it reaches a host.
#[tokio::test]
async fn a_prompt_file_is_checked_before_anything_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("prompt.txt");
    let line = format!(
        "cloud start --provider devin --prompt-file {}",
        file.display()
    );
    let command = parsed(&line).unwrap();
    let mut codes = Vec::new();
    for text in [None, Some(""), Some("Fix the parser")] {
        if let Some(text) = text {
            std::fs::write(&file, text).unwrap();
        }
        let output = execute_output(dir.path(), &command, true).await;
        let printed: Value = serde_json::from_str(&output.stdout).unwrap();
        codes.push(printed["code"].as_str().unwrap().to_owned());
    }
    assert_eq!(codes[..2], ["invalid_arguments", "invalid_arguments"]);
    // The last one is good and only lacks a host.
    assert_ne!(codes[2], "invalid_arguments");
}
