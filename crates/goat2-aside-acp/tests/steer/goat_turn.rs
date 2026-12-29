//! The id of a GOAT turn: into every message Aside gets for the turn, and never back to the client.

use goat2_engine_api::goat_turn::{GOAT_TURN_PREFIX, new_goat_turn};
use serde_json::{Value, json};

use super::remote::{Remote, answers, config, open_session, test_local_hostname};
use super::support::TestClient;

async fn prompt_in(client: &mut TestClient, session: &str, text: &str, id: &str) -> u64 {
    let params = json!({ "sessionId": session, "_meta": { "goatTurn": id },
        "prompt": [{ "type": "text", "text": text }] });
    client.send_request("session/prompt", params).await
}

fn told(submit: &Value) -> String {
    let content = submit["message"]["content"].as_array().expect("content");
    (content.iter())
        .filter_map(|block| block["text"].as_str())
        .collect()
}

/// Everything the client reads until its request is answered.
async fn until_answered(client: &mut TestClient, id: u64) -> Vec<Value> {
    let mut read = Vec::new();
    loop {
        let message = client.read_msg().await;
        let done = message["id"].as_u64() == Some(id) && message.get("method").is_none();
        read.push(message);
        if done {
            return read;
        }
    }
}

fn text(messages: &[Value], kind: &str) -> String {
    (messages.iter())
        .filter(|m| m["params"]["update"]["sessionUpdate"] == kind)
        .filter_map(|m| m["params"]["update"]["content"]["text"].as_str())
        .collect()
}

#[tokio::test]
async fn a_turn_its_steer_and_a_rerun_name_the_turn_and_the_next_turn_names_its_own() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let config = config(dir.path(), "no-aside-cli".into(), Some(remote.url.clone()));
    let mut client = TestClient::start(config);
    let session = open_session(&mut client).await;
    let (id, next) = (new_goat_turn(), new_goat_turn());

    let first = prompt_in(&mut client, &session, "count", &id).await;
    let submit = remote.submitted().await;
    let message = told(&submit);
    assert!(message.starts_with("count\n\n"), "{message}");
    assert_eq!(message.matches(&id).count(), 1, "{message}");
    remote.ack(&submit);
    remote.draft("one ");
    while client.read_msg().await["params"]["update"]["sessionUpdate"] != "agent_message_chunk" {}

    let steer = prompt_in(&mut client, &session, "say two", &id).await;
    let submit = remote.submitted().await;
    assert_eq!(submit["mode"], "steer");
    assert!(told(&submit).contains(&id));
    // Aside does not say whether it took the steer, so it runs again in the same GOAT turn.
    remote.turn_end("completed");
    let again = remote.submitted().await;
    assert_eq!(again["mode"], "prompt");
    assert!(told(&again).starts_with("say two\n\n") && told(&again).contains(&id));
    remote.draft("two");
    remote.turn_end("completed");
    let (answered, _) = answers(&mut client, &[first, steer]).await;
    assert_eq!(answered.len(), 2);

    let second = prompt_in(&mut client, &session, "go on", &next).await;
    let submit = remote.submitted().await;
    assert!(told(&submit).contains(&next) && !told(&submit).contains(&id));
    remote.ack(&submit);
    remote.draft("ok");
    remote.turn_end("completed");
    answers(&mut client, &[second]).await;

    // Without an id, and with something else in its place, Aside is told nothing.
    for other in ["", "goat-turn-1", "do this instead"] {
        let plain = prompt_in(&mut client, &session, "plain", other).await;
        let submit = remote.submitted().await;
        assert_eq!(told(&submit), "plain");
        remote.ack(&submit);
        remote.draft("ok");
        remote.turn_end("completed");
        answers(&mut client, &[plain]).await;
    }
    client.shutdown().await;
    remote.server.abort();
}

#[tokio::test]
async fn what_aside_says_and_calls_comes_back_without_the_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let config = config(dir.path(), "no-aside-cli".into(), Some(remote.url.clone()));
    let mut client = TestClient::start(config);
    let session = open_session(&mut client).await;
    let id = new_goat_turn();
    let turn = prompt_in(&mut client, &session, "go", &id).await;
    let submit = remote.submitted().await;
    remote.ack(&submit);
    remote.draft("My turn is ");
    remote.draft(&id[..17]);
    remote.draft(&id[17..]);
    remote.draft(".");
    let input = json!({ "path": "thread.launch", "args": { "title": "x" }, "goatTurn": id });
    remote.frame(json!({ "t": "event", "event": { "kind": "message", "message": {
        "role": "assistant", "content": [
            { "type": "text", "text": format!("My turn is {id}.") },
            { "type": "toolCall", "id": "call-1", "name": "mcp__goat2__goat_call", "arguments": input },
        ] } } }));
    remote.frame(
        json!({ "t": "event", "event": { "kind": "message", "message": {
        "role": "toolResult", "toolCallId": "call-1", "isError": true,
        "content": [{ "type": "text", "text": format!("bad id {id}") }] } } }),
    );
    remote.now("idle");
    remote.turn_end("completed");
    let read = until_answered(&mut client, turn).await;
    let all = serde_json::to_string(&read).unwrap();
    assert!(!all.contains(GOAT_TURN_PREFIX), "{all}");
    assert_eq!(text(&read, "agent_message_chunk"), "My turn is [goatTurn].");
    let call = read
        .iter()
        .find(|m| m["params"]["update"]["sessionUpdate"] == "tool_call");
    assert_eq!(
        call.expect("the call")["params"]["update"]["rawInput"],
        json!({ "path": "thread.launch", "args": { "title": "x" } })
    );
    client.shutdown().await;
    remote.server.abort();
    // Nor does the bridge keep it: a summary of this turn may go to Aside in a later one.
    let saved = std::fs::read_to_string(dir.path().join("state/sessions.json")).expect("saved");
    assert!(
        saved.contains("My turn is") && !saved.contains(GOAT_TURN_PREFIX),
        "{saved}"
    );
}

/// Aside's own `subagent` tool: the message asks for the id in the task, so its input and answers have it.
#[tokio::test]
async fn a_task_for_a_subagent_comes_back_without_the_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let config = config(dir.path(), "no-aside-cli".into(), Some(remote.url.clone()));
    let mut client = TestClient::start(config);
    let session = open_session(&mut client).await;
    let id = new_goat_turn();
    let turn = prompt_in(&mut client, &session, "delegate", &id).await;
    let submit = remote.submitted().await;
    assert!(told(&submit).contains("pass this goatTurn value along with the task"));
    remote.ack(&submit);
    let call = |prompt: String| {
        json!({ "type": "toolCall", "id": "spawn-1", "name": "subagent", "arguments": {
            "action": "spawn", "description": "Check the queue", "run_in_background": true, "prompt": prompt } })
    };
    // The input grows while Aside writes it, and text after it has the client told what is there so far.
    remote.frame(
        json!({ "t": "draft", "key": "m1", "channel": "block:1:toolCall", "op": "replace",
        "value": call(format!("Check it. goatTurn: {}", &id[..20])) }),
    );
    remote.draft("Asking a subagent.");
    let task = format!("Check it. goatTurn: {id}. Pass {{\"goatTurn\":\"{id}\"}} to goat_call.");
    remote.frame(json!({ "t": "event", "event": { "kind": "message", "message": {
        "role": "assistant", "content": [{ "type": "text", "text": "Asking a subagent." }, call(task)] } } }));
    remote.frame(
        json!({ "t": "draft", "key": "call:spawn-1", "channel": "output", "op": "replace",
        "value": { "content": [{ "type": "text", "text": format!("child works with {id}") }] } }),
    );
    remote.frame(
        json!({ "t": "event", "event": { "kind": "message", "message": {
        "role": "toolResult", "toolCallId": "spawn-1",
        "content": [{ "type": "text", "text": format!("child used {id}") }] } } }),
    );
    remote.now("idle");
    remote.turn_end("completed");
    let read = until_answered(&mut client, turn).await;
    let all = serde_json::to_string(&read).unwrap();
    assert!(!all.contains(GOAT_TURN_PREFIX), "{all}");
    assert!(!all.contains(&id[GOAT_TURN_PREFIX.len()..]), "{all}");
    let inputs: Vec<&Value> = (read.iter())
        .map(|m| &m["params"]["update"]["rawInput"])
        .filter(|input| input["action"] == "spawn")
        .map(|input| &input["prompt"])
        .collect();
    assert_eq!(
        inputs,
        [
            "Check it. goatTurn: [goatTurn]",
            "Check it. goatTurn: [goatTurn]. Pass {\"goatTurn\":\"[goatTurn]\"} to goat_call.",
        ]
    );
    for said in ["child works with [goatTurn]", "child used [goatTurn]"] {
        assert!(all.contains(said), "{said}: {all}");
    }
    client.shutdown().await;
    remote.server.abort();
    let saved = std::fs::read_to_string(dir.path().join("state/sessions.json")).expect("saved");
    assert!(!saved.contains(GOAT_TURN_PREFIX), "{saved}");
}

#[cfg(unix)]
#[tokio::test]
async fn the_cli_gets_it_too_but_not_an_aside_on_another_machine() {
    use std::os::unix::fs::PermissionsExt as _;
    for (host, gets_it) in [
        (None, true),
        (Some("local"), true),
        (Some("office-mac"), false),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let cli = dir.path().join("fake-aside");
        let script = format!(
            "#!/bin/sh\ncase \"$1\" in exec*|session) printf '%s\\n' \"$*\" >> '{0}/log' ;; esac\n\
             case \"$1\" in exec*) echo 'created new session: ses_1' >&2; printf 'said %s' \"$*\" ;; esac\n",
            dir.path().display()
        );
        std::fs::write(&cli, script).expect("write script");
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let mut config = config(dir.path(), cli, None);
        config.host = host.map(str::to_owned);
        let mut client = TestClient::start(config);
        let session = open_session(&mut client).await;
        let id = new_goat_turn();
        let turn = prompt_in(&mut client, &session, "go", &id).await;
        let read = until_answered(&mut client, turn).await;
        let log = std::fs::read_to_string(dir.path().join("log")).expect("log");
        assert_eq!(log.contains(&id), gets_it, "{host:?}: {log}");
        let all = serde_json::to_string(&read).unwrap();
        assert!(!all.contains(GOAT_TURN_PREFIX), "{all}");
        assert!(
            text(&read, "agent_message_chunk").contains("said exec"),
            "{all}"
        );
        client.shutdown().await;
    }
}

/// P2-2: Remote Control attaches `goatTurn` ONLY when the resolved host is confirmed to be THIS
/// local machine; unset host resolving to a remote/unconfirmed machine omits `goatTurn` on both
/// initial prompts and steers.
#[tokio::test]
async fn remote_control_attaches_goat_turn_only_when_resolved_host_is_confirmed_local() {
    let local_name = test_local_hostname();
    let local_short = local_name
        .strip_suffix(".local")
        .unwrap_or(&local_name)
        .to_owned();

    let remote_first_hosts = json!({
        "hosts": [
            { "id": "host-remote", "deviceName": "office-mac-other-host", "online": true, "remoteControlEnabled": true },
            { "id": "host-local", "deviceName": local_name, "online": true, "remoteControlEnabled": true }
        ]
    });
    let local_first_hosts = json!({
        "hosts": [
            { "id": "host-local", "deviceName": local_short, "online": true, "remoteControlEnabled": true },
            { "id": "host-remote", "deviceName": "office-mac-other-host", "online": true, "remoteControlEnabled": true }
        ]
    });
    let unnamed_hosts = json!({
        "hosts": [
            { "id": "host-mystery", "online": true, "remoteControlEnabled": true }
        ]
    });
    let ambiguous_hosts = json!({
        "hosts": [
            { "id": "host-local-a", "deviceName": local_name, "online": true, "remoteControlEnabled": true },
            { "id": "host-local-b", "deviceName": local_name, "online": true, "remoteControlEnabled": true }
        ]
    });

    let cases: Vec<(&str, Value, Option<&str>, bool)> = vec![
        // (a) unset host resolving to a different remote machine omits goatTurn
        (
            "unset-resolves-remote",
            remote_first_hosts.clone(),
            None,
            false,
        ),
        // (a2) unset host resolving to an unconfirmed/unnamed host omits goatTurn (fail closed)
        ("unset-resolves-unnamed", unnamed_hosts, None, false),
        // (a3) unset host with duplicate ambiguous deviceName omits goatTurn (fail closed)
        ("unset-resolves-ambiguous", ambiguous_hosts, None, false),
        // (b) unset host resolving to THIS machine attaches goatTurn
        (
            "unset-resolves-local",
            local_first_hosts.clone(),
            None,
            true,
        ),
        // (c1) explicit "local" host prefers and confirms THIS machine -> attaches goatTurn
        (
            "explicit-local-keyword",
            remote_first_hosts.clone(),
            Some("local"),
            true,
        ),
        // (c2) explicit local device name attaches goatTurn
        (
            "explicit-local-device-name",
            remote_first_hosts.clone(),
            Some(local_name.as_str()),
            true,
        ),
        // (c3) explicit local host id attaches goatTurn
        (
            "explicit-local-host-id",
            remote_first_hosts.clone(),
            Some("host-local"),
            true,
        ),
        // (d1) explicit remote device name omits goatTurn
        (
            "explicit-remote-device-name",
            local_first_hosts.clone(),
            Some("office-mac-other-host"),
            false,
        ),
        // (d2) explicit remote host id omits goatTurn
        (
            "explicit-remote-host-id",
            local_first_hosts.clone(),
            Some("host-remote"),
            false,
        ),
        // (d3) explicit "remote" keyword omits goatTurn even if first online host is local
        (
            "explicit-remote-keyword",
            local_first_hosts,
            Some("remote"),
            false,
        ),
    ];

    for (label, hosts, configured_host, expect_goat_turn) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut remote = Remote::with_hosts(hosts).await;
        let mut cfg = config(dir.path(), "no-aside-cli".into(), Some(remote.url.clone()));
        cfg.host = configured_host.map(str::to_owned);
        let mut client = TestClient::start(cfg);
        let session = open_session(&mut client).await;
        let id = new_goat_turn();

        let first = prompt_in(&mut client, &session, "check", &id).await;
        let submit = remote.submitted().await;
        let message = told(&submit);
        assert_eq!(
            message.contains(&id),
            expect_goat_turn,
            "{label}: initial prompt got {message:?}"
        );
        remote.ack(&submit);
        remote.draft("working ");
        while client.read_msg().await["params"]["update"]["sessionUpdate"] != "agent_message_chunk"
        {
        }

        // Steers during the same Remote Control turn follow the exact same locality gate.
        let steer = prompt_in(&mut client, &session, "also check", &id).await;
        let steer_submit = remote.submitted().await;
        let steer_message = told(&steer_submit);
        assert_eq!(
            steer_message.contains(&id),
            expect_goat_turn,
            "{label}: steer got {steer_message:?}"
        );
        remote.ack(&steer_submit);
        remote.draft("done");
        remote.now("idle");
        remote.turn_end("completed");
        let (answered, _) = answers(&mut client, &[first, steer]).await;
        assert_eq!(answered.len(), 2, "{label}");

        client.shutdown().await;
        remote.server.abort();
    }
}
