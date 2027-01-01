use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    CloudAgentLifecycle as L, CloudAgentProviderIdKnown as Provider, CloudAgentResult,
};
use goat2_host_ports::cloud::{CloudCall, CloudRuntimePort};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::super::shared::testkit::{Kit, NEEDS_SIGN_IN, PUBLIC, eventually, input, repo, row};
use super::*;
use crate::cloud::CloudRuntimeDispatch;

const KEY: &str = "gemini-key-0123456789";

/// What a request held.
#[derive(Debug, Clone)]
struct Asked {
    line: String,
    head: String,
    body: Value,
}

/// A Gemini API on this machine that gives the answers in order and notes the requests.
struct Server {
    port: u16,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Server {
    async fn new(answers: Vec<(u16, Value)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked: Arc<Mutex<Vec<Asked>>> = Arc::default();
        let notes = Arc::clone(&asked);
        tokio::spawn(async move {
            for (status, answer) in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (mut bytes, mut buffer) = (Vec::new(), [0; 4096]);
                let request = loop {
                    let count = stream.read(&mut buffer).await.unwrap();
                    bytes.extend_from_slice(&buffer[..count]);
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let head = head.to_ascii_lowercase();
                    let length = (head.lines())
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .map_or(0, |length| length.parse::<usize>().unwrap());
                    if body.len() >= length {
                        break Asked {
                            line: text.lines().next().unwrap().to_owned(),
                            body: serde_json::from_str(body).unwrap_or(Value::Null),
                            head,
                        };
                    }
                };
                notes.lock().unwrap().push(request);
                let answer = answer.to_string();
                let answer = format!(
                    "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        Self { port, asked }
    }
    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl Origin for Server {
    async fn request(
        &self,
        _: &DriverCall<'_>,
        method: Method,
        path: &str,
    ) -> Result<RequestBuilder, DriverError> {
        let url = format!("http://127.0.0.1:{}/v1beta/interactions{path}", self.port);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        Ok(client.request(method, url))
    }
}

/// An account with a stored key whose Google sign-in was never checked.
fn kit(id: &str) -> Kit {
    let account = json!([{ "instanceId": id, "driver": "antigravity", "enabled": true,
        "secretConfig": ["apiKey"] }]);
    let secrets = json!({ id: { "__config__:apiKey": KEY } });
    Kit::new(tempfile::tempdir().unwrap(), &account, &secrets)
}

fn call<'a>(kit: &'a Kit, id: &str, wake: CloudWakePolicy) -> DriverCall<'a> {
    kit.call_for(Provider::Antigravity, id, wake, Duration::from_secs(60))
}

fn position(environment: Option<&str>) -> String {
    let position = Position {
        interaction: "v1_first".into(),
        environment: environment.map(str::to_owned),
        model: Some("gemini-3.5-flash-lite".into()),
        unsure: false,
    };
    serde_json::to_string(&position).unwrap()
}

fn known(id: &str, environment: Option<&str>) -> SessionRow {
    row(id, "v1_first", &L::Sleeping, Some(&position(environment)))
}

fn send_it() -> CloudAgentControl {
    serde_json::from_value(json!({ "kind": "send", "text": "And this", "allowWake": true }))
        .unwrap()
}

fn refused(result: Result<SessionUpdate, DriverError>) -> String {
    match result {
        Err(DriverError::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

#[tokio::test]
async fn a_start_sends_the_stored_key_and_runs_in_the_background() {
    let kit = kit("start");
    let answer = json!({ "id": "v1_first", "status": "in_progress", "environment_id": "env_1" });
    let server = Server::new(vec![(200, answer)]).await;
    let call = call(&kit, "start", CloudWakePolicy::AllowWake);
    let extra = json!({ "model": "gemini-3.5-flash-lite" });
    let tools = kit.tools(PUBLIC, "exit 1");
    let input = input("antigravityCloud", &extra);
    let started = spawn_with(&server, &tools, &call, &input, &[repo(None)])
        .await
        .unwrap();
    assert_eq!(started.session_id.as_deref(), Some("v1_first"));
    assert_eq!(started.lifecycle, Some(L::Running));
    assert_eq!(started.stream_position, Some(position(Some("env_1"))));
    let [asked] = &server.asked()[..] else {
        panic!("one request")
    };
    assert_eq!(asked.line, "POST /v1beta/interactions HTTP/1.1");
    assert!(asked.head.contains(&format!("x-goog-api-key: {KEY}")));
    assert!(!asked.head.contains("authorization"));
    let body = json!({
        "agent": AGENT, "background": true,
        "agent_config": { "type": "antigravity", "model": "gemini-3.5-flash-lite" },
        "input": [{ "type": "text", "text": "Fix it" }],
        "environment": { "type": "remote", "sources": [{ "type": "repository",
            "source": "https://github.com/acme/app", "target": "/workspace/acme/app" }] },
    });
    assert_eq!(asked.body, body);
    // The dispatcher redacts it from everything this call returns.
    assert_eq!(call.kept_secrets(), [KEY]);
}

#[tokio::test]
async fn private_repositories_and_other_branches_are_refused_before_a_request() {
    let kit = kit("private");
    let server = Server::new(vec![]).await;
    let call = call(&kit, "private", CloudWakePolicy::AllowWake);
    let plain = input("antigravityCloud", &json!({}));
    let gh = r#"echo '{"private": true, "default_branch": "main"}'"#;
    let private = kit.tools(NEEDS_SIGN_IN, gh);
    let why = refused(spawn_with(&server, &private, &call, &plain, &[repo(None)]).await);
    assert!(why.contains("public GitHub repositories only"), "{why}");
    let public = kit.tools(PUBLIC, gh);
    refused(spawn_with(&server, &public, &call, &plain, &[repo(Some("dev"))]).await);
    for extra in [json!({ "effort": "low" }), json!({ "vmPreset": "big" })] {
        let input = input("antigravityCloud", &extra);
        refused(spawn_with(&server, &public, &call, &input, &[]).await);
    }
    assert!(server.asked().is_empty());
}

#[tokio::test]
async fn every_status_has_a_state_and_reading_only_gets() {
    let text = json!([{ "type": "thought" }, { "type": "model_output",
        "content": [{ "type": "text", "text": "All done" }] }]);
    let cases = [
        ("in_progress", L::Running),
        ("requires_action", L::WaitingInput),
        ("completed", L::Sleeping),
        ("incomplete", L::Sleeping),
        ("cancelled", L::Sleeping),
        ("failed", L::Failed),
        ("expired", L::Expired),
        ("brand_new", L::Unknown("not_reported".into())),
    ];
    let kit = kit("read");
    for (status, expected) in cases {
        let answer = json!({ "id": "v1_first", "status": status, "steps": text });
        let server = Server::new(vec![(200, answer)]).await;
        let call = call(&kit, "read", CloudWakePolicy::ReadOnlyCached);
        let read = read_with(&server, &call, &known("read", None))
            .await
            .unwrap();
        assert_eq!(read.lifecycle, Some(expected), "{status}");
        if status == "completed" {
            assert_eq!(read.message.as_deref(), Some("All done"));
            assert!(!read.is_note);
        }
        let asked = server.asked();
        assert_eq!(asked[0].line, "GET /v1beta/interactions/v1_first HTTP/1.1");
    }
    let server = Server::new(vec![(404, json!({ "error": "gone" }))]).await;
    let call = call(&kit, "read", CloudWakePolicy::ReadOnlyCached);
    let read = read_with(&server, &call, &known("read", None))
        .await
        .unwrap();
    // The key may be another one now, so this does not say that the session is over.
    assert_eq!(read.lifecycle, Some(L::Unknown("not_reported".into())));
}

#[tokio::test]
async fn a_message_continues_the_interaction_on_its_machine() {
    let kit = kit("message");
    let server = Server::new(vec![
        (
            200,
            json!({ "id": "v1_first", "status": "completed", "environment_id": "env_1" }),
        ),
        (200, json!({ "id": "v1_second", "status": "in_progress" })),
    ])
    .await;
    let call = call(&kit, "message", CloudWakePolicy::AllowWake);
    // The start did not name its machine, so it is asked for first.
    let sent = control_with(&server, &call, &known("message", None), &send_it())
        .await
        .unwrap();
    assert_eq!(sent.lifecycle, Some(L::Running));
    let next: Position = serde_json::from_str(&sent.stream_position.unwrap()).unwrap();
    assert_eq!(
        (&*next.interaction, next.environment.as_deref()),
        ("v1_second", Some("env_1"))
    );
    let asked = server.asked();
    assert!(asked[0].line.starts_with("GET "));
    let body = &asked[1].body;
    assert_eq!(body["previous_interaction_id"], "v1_first");
    assert_eq!(body["environment"], "env_1");
    assert_eq!(body["agent_config"]["model"], "gemini-3.5-flash-lite");
}

/// The first message may run, so a second one waits until a person looked.
#[tokio::test]
async fn a_message_without_an_answer_is_not_sent_twice() {
    let kit = kit("unsure");
    let server = Server::new(vec![
        (502, json!({})),
        (200, json!({ "id": "v1_first", "status": "completed" })),
    ])
    .await;
    let call = call(&kit, "unsure", CloudWakePolicy::AllowWake);
    let known = known("unsure", Some("env_1"));
    let lost = control_with(&server, &call, &known, &send_it()).await;
    let lost = lost.unwrap();
    assert_eq!(lost.lifecycle, Some(L::Unconfirmed));
    assert!(lost.is_note && lost.message.unwrap().contains("not known whether"));
    let why = refused(control_with(&server, &call, &known, &send_it()).await);
    assert!(why.contains("Start a new session"), "{why}");
    assert_eq!(server.asked().len(), 1);
    // Reading shows the turn before it, which says nothing about the lost message.
    let read = read_with(&server, &call, &known).await.unwrap();
    assert_eq!(read.lifecycle, Some(L::Unconfirmed));
    refused(control_with(&server, &call, &known, &send_it()).await);
    let stop = serde_json::from_value(json!({ "kind": "stop" })).unwrap();
    refused(control_with(&server, &call, &known, &stop).await);
    assert_eq!(server.asked().len(), 2);
    // The mark is kept with the session, so it outlives this process.
    let kept = row(
        "restarted",
        "v1_first",
        &L::Sleeping,
        lost.stream_position.as_deref(),
    );
    assert_eq!(read.stream_position, lost.stream_position);
    let kit = self::kit("restarted");
    let call = self::call(&kit, "restarted", CloudWakePolicy::AllowWake);
    refused(control_with(&server, &call, &kept, &send_it()).await);
    assert_eq!(server.asked().len(), 2);
}

/// The message's new interaction is not known yet, so cancelling the old one would stop nothing.
#[tokio::test]
async fn a_stop_while_a_message_is_on_its_way_claims_nothing() {
    let kit = kit("crossing");
    let server = Server::new(vec![]).await;
    let call = call(&kit, "crossing", CloudWakePolicy::ReadOnlyCached);
    let _message = RESERVED.reserve("crossing", "v1_first").unwrap();
    let stop = serde_json::from_value(json!({ "kind": "stop" })).unwrap();
    let stopped = control_with(&server, &call, &known("crossing", Some("env_1")), &stop).await;
    assert!(
        matches!(stopped, Err(DriverError::Unconfirmed(_))),
        "{stopped:?}"
    );
    assert!(server.asked().is_empty());
}

/// Nothing was sent yet, so the message may be sent again.
#[tokio::test]
async fn a_message_whose_session_cannot_be_read_was_not_sent() {
    let kit = kit("unread");
    let server = Server::new(vec![(502, json!({}))]).await;
    let call = call(&kit, "unread", CloudWakePolicy::AllowWake);
    let why = refused(control_with(&server, &call, &known("unread", None), &send_it()).await);
    assert!(why.contains("was not sent"), "{why}");
    assert!(server.asked()[0].line.starts_with("GET "));
    assert!(!unsure().contains(&("unread".to_owned(), "v1_first".to_owned())));
}

#[tokio::test]
async fn a_stop_cancels_and_a_turn_that_ended_meanwhile_is_no_error() {
    let kit = kit("stop");
    let stop: CloudAgentControl = serde_json::from_value(json!({ "kind": "stop" })).unwrap();
    let call = call(&kit, "stop", CloudWakePolicy::ReadOnlyCached);
    let known = known("stop", Some("env_1"));
    let cancelled = json!({ "id": "v1_first", "status": "cancelled" });
    let server = Server::new(vec![(200, cancelled)]).await;
    let stopped = control_with(&server, &call, &known, &stop).await.unwrap();
    assert_eq!(stopped.lifecycle, Some(L::Sleeping));
    assert_eq!(
        server.asked()[0].line,
        "POST /v1beta/interactions/v1_first/cancel HTTP/1.1"
    );
    for (status, ends) in [("completed", true), ("in_progress", false)] {
        let now = json!({ "id": "v1_first", "status": status });
        let server = Server::new(vec![(400, json!({})), (200, now)]).await;
        let stopped = control_with(&server, &call, &known, &stop).await;
        assert_eq!(stopped.is_ok(), ends, "{status}");
    }
}

#[tokio::test]
async fn a_forbidden_account_sends_nothing_that_costs() {
    let kit = kit("forbidden");
    kit.forbid();
    let now = json!({ "id": "v1_first", "status": "in_progress" });
    let cancelled = json!({ "id": "v1_first", "status": "cancelled" });
    let server = Server::new(vec![(200, now), (200, cancelled)]).await;
    let known = known("forbidden", Some("env_1"));
    let asks = call(&kit, "forbidden", CloudWakePolicy::AllowWake);
    let plain = input("antigravityCloud", &json!({}));
    let tools = kit.tools(PUBLIC, "exit 1");
    let why = refused(spawn_with(&server, &tools, &asks, &plain, &[]).await);
    assert!(why.contains("not allowed"));
    assert!(
        refused(control_with(&server, &asks, &known, &send_it()).await).contains("not allowed")
    );
    assert!(server.asked().is_empty());
    let quiet = call(&kit, "forbidden", CloudWakePolicy::ReadOnlyCached);
    read_with(&server, &quiet, &known).await.unwrap();
    let stop = serde_json::from_value(json!({ "kind": "stop" })).unwrap();
    control_with(&server, &quiet, &known, &stop).await.unwrap();
}

#[tokio::test]
async fn a_quiet_message_and_a_foreign_position_send_nothing() {
    let kit = kit("quiet");
    let server = Server::new(vec![]).await;
    let call = call(&kit, "quiet", CloudWakePolicy::ReadOnlyCached);
    let quiet = serde_json::from_value(json!({ "kind": "send", "text": "Hi" })).unwrap();
    let answer = control_with(&server, &call, &known("quiet", Some("env_1")), &quiet).await;
    assert_eq!(answer, Err(DriverError::WouldWake));
    let odd = r#"{"interaction":"../../models"}"#;
    refused(read_with(&server, &call, &row("quiet", "x", &L::Sleeping, Some(odd))).await);
    assert!(server.asked().is_empty());
}

#[test]
fn an_answer_keeps_every_step_and_leaves_thoughts_out() {
    let output = |text: &str| json!({ "type": "model_output", "content": [{ "text": text }] });
    let interaction = json!({ "id": "v1_first", "status": "completed", "steps": [
        { "type": "thought", "summary": "hidden" }, { "type": "function_call" }, output("Found it."),
        { "type": "code_execution_call" }, { "type": "code_execution_result" }, output(" "), output("Done."),
    ] });
    let interaction: Interaction = serde_json::from_value(interaction).unwrap();
    let position = Position::of(&known("steps", None)).unwrap();
    let agent = |text: &str| Said::Agent(text.into());
    let expected = [
        Said::Steps(1),
        agent("Found it."),
        Said::Steps(1),
        agent("Done."),
    ];
    let read = update(&interaction, position);
    assert_eq!(read.said, expected);
    assert_eq!(read.message.as_deref(), Some("Done."));
}

/// The driver against the test's server. A message is held back until a person asked for a stop.
struct Held {
    server: Server,
    arrived: tokio::sync::Notify,
}

#[async_trait]
impl CloudAgentDriver for Held {
    fn provider(&self) -> Provider {
        Provider::Antigravity
    }
    fn credential_rule(&self) -> CloudAccountRule {
        RULE
    }
    fn capabilities(&self) -> Option<CloudAgentCapabilities> {
        AntigravityCloud.capabilities()
    }
    async fn spawn(
        &self,
        call: &DriverCall<'_>,
        input: &CloudAgentSpawnRequest,
        repos: &[Repository],
    ) -> Result<SessionUpdate, DriverError> {
        spawn_with(&self.server, &Tools::default(), call, input, repos).await
    }
    async fn control(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
        control: &CloudAgentControl,
    ) -> Result<SessionUpdate, DriverError> {
        if matches!(control, CloudAgentControl::Send { .. }) {
            self.arrived.notify_one();
            let record = call.record.as_ref().unwrap();
            eventually("the stop", || record.halted()).await;
        }
        control_with(&self.server, call, known, control).await
    }
}

/// Through the dispatcher: a message that has not gone out when a person stops the session is not sent any more.
#[tokio::test]
async fn a_message_is_not_sent_after_a_stop() {
    let kit = kit("halted");
    let answers = [
        json!({ "id": "v1_first", "status": "requires_action", "environment_id": "env_1" }),
        json!({ "id": "v1_first", "status": "cancelled" }),
    ];
    let driver = Arc::new(Held {
        server: Server::new(answers.map(|answer| (200, answer)).to_vec()).await,
        arrived: tokio::sync::Notify::default(),
    });
    let data = tempfile::tempdir().unwrap();
    let runtime = CloudRuntimeDispatch::with_drivers(data.path().into(), vec![driver.clone()]);
    let run = async |request: Value| {
        let call = CloudCall {
            accounts: &kit.providers,
            holder: None,
        };
        let request = serde_json::from_value(request).unwrap();
        match runtime.run(call, &request).await {
            Ok(CloudAgentResult::Session { session, .. }) => Ok(*session),
            Ok(other) => panic!("not a session: {other:?}"),
            Err(error) => Err(error.message),
        }
    };
    let start = json!({ "kind": "spawn", "input": { "providerId": "antigravityCloud", "prompt": "Fix it" } });
    let id = run(start).await.unwrap().id;
    let control = |control: Value| json!({ "kind": "control", "id": id, "control": control });
    let send = control(json!({ "kind": "send", "text": "And this", "allowWake": true }));
    let stop = async {
        driver.arrived.notified().await;
        run(control(json!({ "kind": "stop" }))).await
    };
    let (sent, stopped) = tokio::join!(run(send), stop);
    assert!(sent.unwrap_err().contains("stopped meanwhile"));
    assert_eq!(stopped.unwrap().lifecycle, L::Sleeping);
    let asked: Vec<String> = (driver.server.asked().iter())
        .map(|asked| asked.line.clone())
        .collect();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[1].contains("/v1_first/cancel"));
}

/// The table "Model selection" of the agent's documentation. Its section "Limitations" says that thinking_level is answered with an
/// error, so no effort is offered, and one that is asked for refuses the start.
#[test]
fn the_documented_models_are_offered_without_an_effort() {
    let models = AntigravityCloud.capabilities().unwrap().models;
    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    let documented = [
        "gemini-4-hydrogen",
        "gemini-4-carbon",
        "gemini-4-neon",
        "gemini-helium",
        "gemini-3.8-flash",
        "gemini-3.6-flash",
        "gemini-3.5-flash-lite",
    ];
    assert_eq!(ids, documented);
    assert_eq!(models[3].label.as_deref(), Some("Gemini Helium"));
    assert!(models.iter().all(|model| model.efforts.is_empty()));
}
