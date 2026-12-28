//! What a Remote Control turn reports (tool inputs, context size), and what a mode change, a resumed session
//! and the local CLI tell the client and Aside.

#[path = "support/remote.rs"]
mod remote;
mod support;

use std::path::Path;
use std::sync::atomic::Ordering;

#[cfg(unix)]
use remote::NO_PLAN;
use remote::{LOSES_ANSWERS, Remote, answers, config, new_session, open_session, prompt};
use serde_json::{Value, json};
use support::TestClient;

fn client_of(remote: &Remote, dir: &Path) -> TestClient {
    let url = Some(remote.url.clone());
    TestClient::start(config(dir, "nonexistent-aside-cli".into(), url))
}

/// A turn that runs in Aside: the bridge, its session and the open prompt.
async fn turn(remote: &mut Remote, dir: &Path) -> (TestClient, String, u64) {
    let mut client = client_of(remote, dir);
    let session = open_session(&mut client).await;
    let first = prompt(&mut client, &session, "go").await;
    let submit = remote.submitted().await;
    remote.ack(&submit);
    (client, session, first)
}

/// A session that ran a turn, so Aside has a session of its own for it.
async fn bound(remote: &mut Remote, dir: &Path) -> (TestClient, String) {
    let (mut client, session, first) = turn(remote, dir).await;
    remote.turn_end("completed");
    answers(&mut client, &[first]).await;
    (client, session)
}

/// Runs a turn from its prompt to its end.
async fn run(remote: &mut Remote, client: &mut TestClient, session: &str) {
    let id = prompt(client, session, "go on").await;
    let submit = remote.submitted().await;
    remote.ack(&submit);
    remote.turn_end("completed");
    let (answered, _) = answers(client, &[id]).await;
    assert_eq!(answered, [(id, "end_turn".to_owned())]);
}

fn tool_draft(id: &str, input: Value) -> Value {
    let mut call = json!({ "id": id, "name": "bash" });
    if !input.is_null() {
        call["arguments"] = input;
    }
    json!({ "t": "draft", "key": "m1", "channel": "block:1:toolCall", "op": "replace", "value": call })
}

fn message(message: Value) -> Value {
    json!({ "t": "event", "event": { "kind": "message", "message": message } })
}

fn tool_result(id: &str) -> Value {
    message(json!({ "role": "toolResult", "toolCallId": id, "content": [{ "text": "ok" }] }))
}

/// The updates of these kinds up to the answer of the request.
async fn updates(client: &mut TestClient, request: u64, kinds: &[&str]) -> Vec<Value> {
    let mut updates = Vec::new();
    loop {
        let message = client.read_msg().await;
        if message["id"] == json!(request) {
            return updates;
        }
        let update = &message["params"]["update"];
        if kinds.iter().any(|kind| update["sessionUpdate"] == *kind) {
            updates.push(update.clone());
        }
    }
}

const TOOLS: &[&str] = &["tool_call", "tool_call_update"];

/// Reads up to the next message that has it.
async fn next(client: &mut TestClient, wanted: impl Fn(&Value) -> bool) -> Value {
    loop {
        let message = client.read_msg().await;
        if wanted(&message) {
            return message;
        }
    }
}

fn is_update(message: &Value, kind: &str) -> bool {
    message["params"]["update"]["sessionUpdate"] == kind
}

/// The client draws a running tool once, so it has to get the whole input with it. How long a draft is held
/// is tested beside the code, on a clock of its own.
#[tokio::test]
async fn a_tool_input_that_grows_is_reported_once_it_is_whole() {
    let whole = json!({ "command": "ls -la" });
    for drafts in [
        vec![json!({}), json!({ "command": "ls" }), whole.clone()],
        vec![json!("{\"comm"), json!("{\"command\":\"ls -la\"}")],
        vec![Value::Null, whole.clone()],
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut remote = Remote::start().await;
        let (mut client, _, first) = turn(&mut remote, dir.path()).await;
        for input in drafts {
            remote.frame(tool_draft("t1", input));
            // Nothing in it, so the call is not over.
            remote.draft("");
        }
        remote.frame(tool_result("t1"));
        remote.turn_end("completed");
        let tools = updates(&mut client, first, TOOLS).await;
        let new = tools.iter().filter(|u| u["sessionUpdate"] == "tool_call");
        assert_eq!(new.count(), 1, "{tools:?}");
        assert_eq!(tools[0]["title"], "bash");
        assert_eq!(tools[0]["kind"], "execute");
        assert_eq!(tools[0]["status"], "in_progress");
        // One update more on a machine that stalls between two drafts.
        let [.., input, result] = &tools[..] else {
            panic!("{tools:?}");
        };
        assert_eq!(input["rawInput"], whole);
        assert_eq!(result["status"], "completed");
        client.shutdown().await;
        remote.server.abort();
    }
}

/// Nothing else arrives while the tool works. The client sees it all the same, and a later input too.
#[tokio::test]
async fn a_running_tool_shows_without_a_further_frame() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let (mut client, _, first) = turn(&mut remote, dir.path()).await;
    remote.frame(tool_draft("t1", json!({ "command": "ls" })));
    let shown = next(&mut client, |m| is_update(m, "tool_call")).await;
    let input = &shown["params"]["update"]["rawInput"];
    assert_eq!(*input, json!({ "command": "ls" }));
    remote.frame(tool_draft("t1", json!({ "command": "ls -la" })));
    let changed = next(&mut client, |m| is_update(m, "tool_call_update")).await;
    let input = &changed["params"]["update"]["rawInput"];
    assert_eq!(*input, json!({ "command": "ls -la" }));
    remote.frame(tool_result("t1"));
    remote.turn_end("completed");
    let tools = updates(&mut client, first, TOOLS).await;
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(tools[0]["status"], "completed");
    client.shutdown().await;
    remote.server.abort();
}

/// Text after a tool call comes after it for the client too.
#[tokio::test]
async fn a_held_tool_call_goes_out_before_the_text_that_follows_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let (mut client, _, first) = turn(&mut remote, dir.path()).await;
    remote.frame(tool_draft("t1", json!({ "command": "ls" })));
    remote.draft("next");
    remote.turn_end("completed");
    let seen = updates(&mut client, first, &["tool_call", "agent_message_chunk"]).await;
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(seen[0]["rawInput"], json!({ "command": "ls" }));
    assert_eq!(seen[1]["content"]["text"], "next");
    client.shutdown().await;
    remote.server.abort();
}

#[tokio::test]
async fn a_tool_call_without_drafts_is_reported_from_its_message() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let (mut client, _, first) = turn(&mut remote, dir.path()).await;
    let input = json!({ "path": "a.rs" });
    remote.frame(message(json!({ "role": "assistant", "content": [
        { "type": "toolCall", "id": "t1", "name": "read_file", "arguments": input }
    ] })));
    remote.frame(tool_result("t1"));
    remote.turn_end("completed");
    let tools = updates(&mut client, first, TOOLS).await;
    assert_eq!(tools.len(), 2, "{tools:?}");
    assert_eq!(tools[0]["sessionUpdate"], "tool_call");
    assert_eq!(tools[0]["title"], "read_file");
    assert_eq!(tools[0]["rawInput"], input);
    client.shutdown().await;
    remote.server.abort();
}

/// The client checks an answer against the newest command, so a change during the question is not held
/// back. The request replaces the input of the row, so the real one is sent again with the result.
#[tokio::test]
async fn an_approval_sees_the_tool_input_and_does_not_replace_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let question = json!({ "kind": "approval", "toolCallId": "t1", "title": "Run a command" });
    remote.set("suspension", question);
    let (mut client, _, first) = turn(&mut remote, dir.path()).await;
    remote.frame(message(json!({ "role": "assistant", "content": [
        { "type": "toolCall", "id": "t1", "name": "bash", "arguments": { "command": "ls" } }
    ] })));
    remote.frame(json!({ "t": "event", "event": { "kind": "park" } }));
    let shown = next(&mut client, |m| {
        is_update(m, "tool_call") || m["method"] == "session/request_permission"
    })
    .await;
    let input = &shown["params"]["update"]["rawInput"];
    assert_eq!(*input, json!({ "command": "ls" }), "{shown}");
    let asked = next(&mut client, |m| m["method"] == "session/request_permission").await;

    remote.frame(json!({ "t": "session", "session": { "status": "suspended" } }));
    remote.frame(tool_draft("t1", json!({ "command": "ls -la" })));
    let changed = next(&mut client, |m| is_update(m, "tool_call_update")).await;
    let input = &changed["params"]["update"]["rawInput"];
    assert_eq!(*input, json!({ "command": "ls -la" }));

    let allow = json!({ "outcome": { "outcome": "selected", "optionId": "allow_once" } });
    client
        .send_raw(json!({ "jsonrpc": "2.0", "id": asked["id"], "result": allow }))
        .await;
    remote.frame(tool_result("t1"));
    remote.turn_end("completed");
    let tools = updates(&mut client, first, TOOLS).await;
    assert_eq!(tools.len(), 2, "{tools:?}");
    assert_eq!(tools[0]["title"], "bash");
    assert_eq!(tools[0]["kind"], "execute");
    assert_eq!(tools[0]["rawInput"], json!({ "command": "ls -la" }));
    assert_eq!(tools[1]["status"], "completed");
    client.shutdown().await;
    remote.server.abort();
}

fn reply(usage: Value) -> Value {
    message(json!({ "role": "assistant", "content": [], "usage": usage }))
}

/// The gauges a turn of these frames reports, as used and size.
async fn gauges(models: Option<Value>, frames: Vec<Value>, end_usage: Value) -> Vec<(u64, u64)> {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = match models {
        Some(models) => Remote::with_models(models).await,
        None => Remote::start().await,
    };
    let (mut client, _, first) = turn(&mut remote, dir.path()).await;
    for frame in frames {
        remote.frame(frame);
    }
    remote.frame(json!({ "t": "event", "event": {
        "kind": "turnEnd", "status": "completed", "usage": end_usage
    } }));
    let updates = updates(&mut client, first, &["usage_update"]).await;
    client.shutdown().await;
    remote.server.abort();
    let number = |update: &Value, key: &str| update[key].as_u64().expect("a number");
    let gauge = |update: &Value| (number(update, "used"), number(update, "size"));
    updates.iter().map(gauge).collect()
}

#[tokio::test]
async fn token_usage_of_a_message_becomes_the_context_gauge() {
    let first = json!({ "input": 100, "output": 20, "cacheRead": 1000, "cacheWrite": 5 });
    let second = json!({ "input": 10, "output": 5, "cacheRead": 1200, "totalTokens": 1215 });
    // An aborted message reports zeros, and the sum of the steps at the end is no context.
    let none = json!({ "input": 0, "output": 0, "totalTokens": 0 });
    let sum = json!({ "totalTokens": 2340 });
    let frames = vec![reply(first), reply(second), reply(none)];
    assert_eq!(
        gauges(None, frames, sum).await,
        [(1125, 200_000), (1215, 200_000)]
    );
}

#[tokio::test]
async fn token_usage_of_the_turn_counts_when_it_had_one_message_without_any() {
    let total = json!({ "totalTokens": 900 });
    let quiet = || reply(Value::Null);
    let one = gauges(None, vec![quiet()], total.clone()).await;
    assert_eq!(one, [(900, 200_000)]);
    let two = gauges(None, vec![quiet(), quiet()], total).await;
    assert!(two.is_empty(), "{two:?}");
}

/// ACP needs a number. The client takes zero for an unknown window.
#[tokio::test]
async fn an_unknown_context_window_is_not_guessed() {
    let models = json!([{ "id": "normal", "name": "Normal", "provider": "aside" }]);
    let usage = json!({ "totalTokens": 900 });
    let gauges = gauges(Some(models), vec![reply(usage)], Value::Null).await;
    assert_eq!(gauges, [(900, 0)]);
}

fn option<'a>(options: &'a Value, id: &str) -> &'a Value {
    let mut options = options.as_array().expect("options").iter();
    options.find(|option| option["id"] == id).expect("option")
}

/// The mode is there at once, however long Aside takes. The client takes a late answer for a bridge that
/// hangs, so that comes at once too.
#[tokio::test]
async fn a_mode_change_shows_at_once_and_reaches_the_aside_session() {
    for (method, key, value) in [
        ("session/set_mode", "modeId", "guard"),
        ("session/set_config_option", "value", "guard"),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut remote = Remote::start().await;
        let (mut client, session) = bound(&mut remote, dir.path()).await;
        remote.hold_updates(true);
        let mut params = json!({ "sessionId": session, "configId": "mode" });
        params[key] = json!(value);
        // A second request for the same options finds them sent.
        client.call(method, params.clone()).await;
        let (answer, seen) = client.call(method, params).await;
        assert!(answer.get("error").is_none(), "{answer}");
        let shown = seen
            .iter()
            .find(|m| is_update(m, "config_option_update"))
            .expect("the options");
        let mode = option(&shown["params"]["update"]["configOptions"], "mode");
        assert_eq!(mode["currentValue"], "guard");
        remote.receives("sessions.update", 1).await;
        remote.hold_updates(false);
        // The next turn waits for the change and sends nothing again.
        run(&mut remote, &mut client, &session).await;
        let sent = remote.bodies("sessions.update");
        assert_eq!(sent.len(), 1, "{method}: {sent:?}");
        assert_eq!(sent[0]["permissionMode"], "guard");
        assert_eq!(sent[0]["sessionId"], "ses_rc");
        client.shutdown().await;
        remote.server.abort();
    }
}

async fn cancel(client: &mut TestClient, session: &str, waiting: u64) {
    let params = json!({ "sessionId": session });
    client.send_request("session/cancel", params).await;
    let (answered, _) = answers(client, &[waiting]).await;
    assert_eq!(answered, [(waiting, "cancelled".to_owned())]);
}

/// Aside is slow to take a new folder. The prompt that sends it can be cancelled, and as nobody knows
/// whether Aside got it, the next prompt sends it again.
#[tokio::test]
async fn a_prompt_that_waits_for_its_own_options_can_be_cancelled() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let (mut client, session) = bound(&mut remote, dir.path()).await;
    resume(&mut client, &session, &["/second"]).await;
    remote.hold_updates(true);
    let waiting = prompt(&mut client, &session, "go on").await;
    remote.receives("sessions.update", 1).await;
    cancel(&mut client, &session, waiting).await;
    remote.hold_updates(false);
    run(&mut remote, &mut client, &session).await;
    let sent = remote.bodies("sessions.update");
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0], sent[1]);
    client.shutdown().await;
    remote.server.abort();
}

/// A mode change is on its way to one session. Another one runs meanwhile, and a command that waits behind
/// it can be cancelled.
#[tokio::test]
async fn a_slow_mode_change_holds_up_neither_a_cancel_nor_another_session() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let (mut client, session) = bound(&mut remote, dir.path()).await;
    let other = new_session(&mut client).await;
    run(&mut remote, &mut client, &other).await;
    remote.hold_updates(true);
    let params = json!({ "sessionId": session, "modeId": "guard" });
    client.call("session/set_mode", params).await;
    remote.receives("sessions.update", 1).await;
    run(&mut remote, &mut client, &other).await;

    let waiting = prompt(&mut client, &session, "/proactive on").await;
    // The command waits right after this.
    next(&mut client, |m| is_update(m, "config_option_update")).await;
    client.call("authenticate", json!({})).await;
    cancel(&mut client, &session, waiting).await;
    remote.hold_updates(false);
    run(&mut remote, &mut client, &session).await;
    let sent = remote.bodies("sessions.update");
    let last = sent.last().expect("an update");
    assert_eq!(last["permissionMode"], "guard", "{sent:?}");
    assert_eq!(last["runtimeConfig"]["proactiveMode"], true, "{sent:?}");
    client.shutdown().await;
    remote.server.abort();
}

/// Aside took a mode, but its answer got lost, and so did the way back. The session looks as before, and
/// still Aside may run in the other mode.
#[tokio::test]
async fn options_with_an_unknown_outcome_are_sent_again() {
    for restart in [false, true] {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut remote = Remote::start().await;
        let (mut client, session) = bound(&mut remote, dir.path()).await;
        remote.now(LOSES_ANSWERS);
        for (count, mode) in [(1, "guard"), (2, "full-access")] {
            let params = json!({ "sessionId": session, "modeId": mode });
            client.call("session/set_mode", params).await;
            remote.receives("sessions.update", count).await;
        }
        if restart {
            client.shutdown().await;
            client = client_of(&remote, dir.path());
        }
        remote.now("idle");
        resume(&mut client, &session, &[]).await;
        run(&mut remote, &mut client, &session).await;
        run(&mut remote, &mut client, &session).await;
        let sent = remote.bodies("sessions.update");
        assert_eq!(sent.len(), 3, "restart: {restart}, {sent:?}");
        assert_eq!(sent[2]["permissionMode"], "full-access");
        client.shutdown().await;
        remote.server.abort();
    }
}

async fn open_with(client: &mut TestClient, folder: &str) -> String {
    let params = json!({ "cwd": "/work", "additionalDirectories": [folder] });
    let (new, _) = client.call("session/new", params).await;
    new["result"]["sessionId"].as_str().expect("sid").to_owned()
}

async fn resume(client: &mut TestClient, session: &str, folders: &[&str]) {
    let params = json!({ "sessionId": session, "additionalDirectories": folders });
    let (resumed, _) = client.call("session/resume", params).await;
    assert!(resumed.get("error").is_none(), "{resumed}");
}

#[tokio::test]
async fn a_resumed_session_keeps_its_folders_and_aside_gets_the_new_ones() {
    for live in [false, true] {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut remote = Remote::start().await;
        let mut client = client_of(&remote, dir.path());
        let session = open_with(&mut client, "/first").await;
        run(&mut remote, &mut client, &session).await;
        if !live {
            client.shutdown().await;
            client = client_of(&remote, dir.path());
        }
        resume(&mut client, &session, &["/first", " /second ", ""]).await;
        run(&mut remote, &mut client, &session).await;
        run(&mut remote, &mut client, &session).await;
        let sent = remote.bodies("sessions.update");
        assert_eq!(sent.len(), 1, "live: {live}, {sent:?}");
        assert_eq!(
            sent[0]["runtimeConfig"]["workingDirs"],
            json!(["/work", "/first", "/second"])
        );
        // One socket for each turn: no turn ran twice.
        assert_eq!(remote.sockets.load(Ordering::SeqCst), 3);
        client.shutdown().await;
        remote.server.abort();
    }
}

/// A record of an older bridge does not say which folders Aside has. They are the ones it stored.
#[tokio::test]
async fn a_session_of_an_older_bridge_resumes_without_an_update() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let mut client = client_of(&remote, dir.path());
    let session = open_with(&mut client, "/first").await;
    run(&mut remote, &mut client, &session).await;
    client.shutdown().await;
    let path = dir.path().join("state").join("sessions.json");
    let stored = std::fs::read_to_string(&path).expect("sessions");
    let mut stored: Value = serde_json::from_str(&stored).expect("json");
    let record = stored[&session].as_object_mut().expect("record");
    record.remove("committedDirs");
    std::fs::write(&path, stored.to_string()).expect("write");

    let mut client = client_of(&remote, dir.path());
    resume(&mut client, &session, &["/first"]).await;
    run(&mut remote, &mut client, &session).await;
    assert_eq!(remote.called("sessions.update"), 0);
    client.shutdown().await;
    remote.server.abort();
}

/// What the session says about the mode Guard, in its options and in its modes.
fn guard_texts(opened: &Value) -> [String; 2] {
    let options = option(&opened["result"]["configOptions"], "mode")["options"].clone();
    let modes = opened["result"]["modes"]["availableModes"].clone();
    [(options, "value"), (modes, "id")].map(|(entries, key)| guard_text(&entries, key))
}

fn guard_text(entries: &Value, key: &str) -> String {
    let mut entries = entries.as_array().expect("entries").iter();
    let guard = entries.find(|entry| entry[key] == "guard").expect("guard");
    guard["description"].as_str().expect("text").to_owned()
}

#[cfg(unix)]
#[track_caller]
fn assert_denies(text: &str) {
    assert!(text.contains("denied without asking"), "{text}");
    assert!(text.contains("Remote Control"), "{text}");
}

#[tokio::test]
async fn guard_over_remote_control_asks() {
    let dir = tempfile::tempdir().expect("tempdir");
    let remote = Remote::start().await;
    let mut client = client_of(&remote, dir.path());
    let (opened, _) = client.call("session/new", json!({ "cwd": "" })).await;
    for text in guard_texts(&opened) {
        assert!(text.starts_with("Ask before"), "{text}");
    }
    client.shutdown().await;
    remote.server.abort();
}

#[cfg(unix)]
mod cli {
    use std::path::PathBuf;

    use super::*;

    /// An Aside CLI that logs its calls and answers each run.
    fn fake_cli(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = format!(
            r#"#!/bin/sh
cd "{}"
echo "$*" >> log
case "$1 $2" in
  "session resume") echo "continuing existing session: ses_1" >&2; printf ok ;;
  exec*) echo "created new session: ses_1" >&2; printf ok ;;
esac
"#,
            dir.display()
        );
        let path = dir.join("fake-aside");
        std::fs::write(&path, script).expect("write script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    async fn run_cli(client: &mut TestClient, session: &str) {
        let id = prompt(client, session, "go").await;
        let (answered, _) = answers(client, &[id]).await;
        assert_eq!(answered, [(id, "end_turn".to_owned())]);
    }

    #[tokio::test]
    async fn guard_over_the_cli_says_that_it_denies_without_asking() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut client = TestClient::start(config(dir.path(), fake_cli(dir.path()), None));
        let (opened, _) = client.call("session/new", json!({ "cwd": "" })).await;
        guard_texts(&opened)
            .iter()
            .for_each(|text| assert_denies(text));
        let session = opened["result"]["sessionId"].as_str().expect("sid");
        let (resumed, _) = client
            .call("session/resume", json!({ "sessionId": session }))
            .await;
        guard_texts(&resumed)
            .iter()
            .for_each(|text| assert_denies(text));
        client.shutdown().await;
    }

    /// Remote Control refuses the first turn, which then runs in the CLI. Nobody is asked there.
    #[tokio::test]
    async fn the_guard_text_changes_when_a_session_falls_back_to_the_cli() {
        let dir = tempfile::tempdir().expect("tempdir");
        let remote = Remote::start().await;
        let config = config(dir.path(), fake_cli(dir.path()), Some(remote.url.clone()));
        let mut client = TestClient::start(config);
        let session = open_session(&mut client).await;
        remote.now(NO_PLAN);
        let id = prompt(&mut client, &session, "go").await;
        let options = updates(&mut client, id, &["config_option_update"]).await;
        assert_eq!(options.len(), 1, "{options:?}");
        let mode = option(&options[0]["configOptions"], "mode");
        assert_denies(&guard_text(&mode["options"], "value"));
        client.shutdown().await;
        remote.server.abort();
    }

    /// The CLI has no option for more folders, so a resumed session reads about them in the prompt, once.
    #[tokio::test]
    async fn a_resumed_cli_session_is_told_about_a_new_folder_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cli = fake_cli(dir.path());
        let mut client = TestClient::start(config(dir.path(), cli.clone(), None));
        let cwd = dir.path().to_string_lossy().into_owned();
        let (new, _) = client.call("session/new", json!({ "cwd": cwd })).await;
        let session = new["result"]["sessionId"].as_str().expect("sid").to_owned();
        run_cli(&mut client, &session).await;
        client.shutdown().await;

        let mut client = TestClient::start(config(dir.path(), cli, None));
        let params =
            json!({ "sessionId": session, "cwd": cwd, "additionalDirectories": ["/second"] });
        client.call("session/resume", params).await;
        let told = || {
            let log = std::fs::read_to_string(dir.path().join("log")).expect("log");
            assert_eq!(log.matches("exec ").count(), 1, "{log}");
            log.matches("[Additional workspace directories: /second]")
                .count()
        };
        assert_eq!(told(), 0);
        run_cli(&mut client, &session).await;
        assert_eq!(told(), 1);
        run_cli(&mut client, &session).await;
        assert_eq!(told(), 1);
        client.shutdown().await;
    }
}
