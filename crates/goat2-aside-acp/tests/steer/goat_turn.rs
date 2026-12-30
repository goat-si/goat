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
    content.iter().filter_map(|b| b["text"].as_str()).collect()
}

async fn until_answered(client: &mut TestClient, id: u64) -> Vec<Value> {
    let mut read = Vec::new();
    loop {
        let msg = client.read_msg().await;
        let done = msg["id"].as_u64() == Some(id) && msg.get("method").is_none();
        read.push(msg);
        if done {
            return read;
        }
    }
}

fn text(messages: &[Value], kind: &str) -> String {
    messages
        .iter()
        .filter(|m| m["params"]["update"]["sessionUpdate"] == kind)
        .filter_map(|m| m["params"]["update"]["content"]["text"].as_str())
        .collect()
}

async fn start_remote(
    hosts: Option<Value>,
    host: Option<&str>,
) -> (tempfile::TempDir, Remote, TestClient, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let remote = match hosts {
        Some(h) => Remote::with_hosts(h).await,
        None => Remote::start().await,
    };
    let mut cfg = config(dir.path(), "no-aside-cli".into(), Some(remote.url.clone()));
    cfg.host = host.map(str::to_owned);
    let mut client = TestClient::start(cfg);
    let session = open_session(&mut client).await;
    (dir, remote, client, session)
}

#[tokio::test]
async fn a_turn_its_steer_and_a_rerun_name_the_turn_and_the_next_turn_names_its_own() {
    let (_dir, mut remote, mut client, session) = start_remote(None, None).await;
    let (id, next) = (new_goat_turn(), new_goat_turn());
    let done = |r: &Remote, s: &str| {
        r.draft(s);
        r.turn_end("completed");
    };
    let first = prompt_in(&mut client, &session, "count", &id).await;
    let submit = remote.submitted().await;
    let msg = told(&submit);
    assert!(msg.starts_with("count\n\n") && msg.matches(&id).count() == 1);
    remote.ack(&submit);
    remote.draft("one ");
    while client.read_msg().await["params"]["update"]["sessionUpdate"] != "agent_message_chunk" {}
    let steer = prompt_in(&mut client, &session, "say two", &id).await;
    let submit = remote.submitted().await;
    assert!(submit["mode"] == "steer" && told(&submit).contains(&id));
    remote.turn_end("completed");
    let again = remote.submitted().await;
    assert!(
        again["mode"] == "prompt"
            && told(&again).starts_with("say two\n\n")
            && told(&again).contains(&id)
    );
    done(&remote, "two");
    assert_eq!(answers(&mut client, &[first, steer]).await.0.len(), 2);
    let second = prompt_in(&mut client, &session, "go on", &next).await;
    let submit = remote.submitted().await;
    assert!(told(&submit).contains(&next) && !told(&submit).contains(&id));
    remote.ack(&submit);
    done(&remote, "ok");
    answers(&mut client, &[second]).await;
    for other in ["", "goat-turn-1", "do this instead"] {
        let plain = prompt_in(&mut client, &session, "plain", other).await;
        let submit = remote.submitted().await;
        assert_eq!(told(&submit), "plain");
        remote.ack(&submit);
        done(&remote, "ok");
        answers(&mut client, &[plain]).await;
    }
    client.shutdown().await;
    remote.server.abort();
}

fn msg_event(msg: Value) -> Value {
    json!({ "t": "event", "event": { "kind": "message", "message": msg } })
}

#[tokio::test]
async fn what_aside_says_and_calls_comes_back_without_the_id() {
    let (dir, mut remote, mut client, session) = start_remote(None, None).await;
    let id = new_goat_turn();
    let turn = prompt_in(&mut client, &session, "go", &id).await;
    let submit = remote.submitted().await;
    remote.ack(&submit);
    for chunk in ["My turn is ", &id[..17], &id[17..], "."] {
        remote.draft(chunk);
    }
    let input = json!({ "path": "thread.launch", "args": { "title": "x" }, "goatTurn": id });
    remote.frame(msg_event(json!({"role":"assistant","content":[
        {"type":"text","text":format!("My turn is {id}.")},
        {"type":"toolCall","id":"call-1","name":"mcp__goat2__goat_call","arguments":input}
    ]})));
    remote.frame(msg_event(
        json!({"role":"toolResult","toolCallId":"call-1","isError":true,
        "content":[{"type":"text","text":format!("bad id {id}")}]}),
    ));
    remote.now("idle");
    remote.turn_end("completed");
    let read = until_answered(&mut client, turn).await;
    let all = serde_json::to_string(&read).unwrap();
    assert!(!all.contains(GOAT_TURN_PREFIX));
    assert_eq!(text(&read, "agent_message_chunk"), "My turn is [goatTurn].");
    let call = read
        .iter()
        .find(|m| m["params"]["update"]["sessionUpdate"] == "tool_call")
        .unwrap();
    assert_eq!(
        call["params"]["update"]["rawInput"],
        json!({"path":"thread.launch","args":{"title":"x"}})
    );
    client.shutdown().await;
    remote.server.abort();
    let saved = std::fs::read_to_string(dir.path().join("state/sessions.json")).expect("saved");
    assert!(saved.contains("My turn is") && !saved.contains(GOAT_TURN_PREFIX));
}

#[tokio::test]
async fn a_task_for_a_subagent_comes_back_without_the_id() {
    let (dir, mut remote, mut client, session) = start_remote(None, None).await;
    let id = new_goat_turn();
    let turn = prompt_in(&mut client, &session, "delegate", &id).await;
    let submit = remote.submitted().await;
    assert!(told(&submit).contains("pass this goatTurn value along with the task"));
    remote.ack(&submit);
    let call = |prompt: String| {
        json!({"type":"toolCall","id":"spawn-1","name":"subagent","arguments":{
        "action":"spawn","description":"Check the queue","run_in_background":true,"prompt":prompt}})
    };
    remote.frame(
        json!({"t":"draft","key":"m1","channel":"block:1:toolCall","op":"replace",
        "value":call(format!("Check it. goatTurn: {}", &id[..20]))}),
    );
    remote.draft("Asking a subagent.");
    let task = format!("Check it. goatTurn: {id}. Pass {{\"goatTurn\":\"{id}\"}} to goat_call.");
    remote.frame(msg_event(json!({"role":"assistant","content":[{"type":"text","text":"Asking a subagent."},call(task)]})));
    remote.frame(
        json!({"t":"draft","key":"call:spawn-1","channel":"output","op":"replace",
        "value":{"content":[{"type":"text","text":format!("child works with {id}")}]}}),
    );
    remote.frame(msg_event(
        json!({"role":"toolResult","toolCallId":"spawn-1",
        "content":[{"type":"text","text":format!("child used {id}")}]}),
    ));
    remote.now("idle");
    remote.turn_end("completed");
    let read = until_answered(&mut client, turn).await;
    let all = serde_json::to_string(&read).unwrap();
    assert!(!all.contains(GOAT_TURN_PREFIX) && !all.contains(&id[GOAT_TURN_PREFIX.len()..]));
    let inputs: Vec<&Value> = read
        .iter()
        .map(|m| &m["params"]["update"]["rawInput"])
        .filter(|i| i["action"] == "spawn")
        .map(|i| &i["prompt"])
        .collect();
    assert_eq!(
        inputs,
        [
            "Check it. goatTurn: [goatTurn]",
            "Check it. goatTurn: [goatTurn]. Pass {\"goatTurn\":\"[goatTurn]\"} to goat_call."
        ]
    );
    assert!(all.contains("child works with [goatTurn]") && all.contains("child used [goatTurn]"));
    client.shutdown().await;
    remote.server.abort();
    assert!(
        !std::fs::read_to_string(dir.path().join("state/sessions.json"))
            .unwrap()
            .contains(GOAT_TURN_PREFIX)
    );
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
        let mut cfg = config(dir.path(), cli, None);
        cfg.host = host.map(str::to_owned);
        let mut client = TestClient::start(cfg);
        let session = open_session(&mut client).await;
        let id = new_goat_turn();
        let turn = prompt_in(&mut client, &session, "go", &id).await;
        let read = until_answered(&mut client, turn).await;
        let log = std::fs::read_to_string(dir.path().join("log")).expect("log");
        let all = serde_json::to_string(&read).unwrap();
        assert_eq!(log.contains(&id), gets_it, "{host:?}: {log}");
        assert!(!all.contains(GOAT_TURN_PREFIX));
        assert!(text(&read, "agent_message_chunk").contains("said exec"));
        client.shutdown().await;
    }
}

#[tokio::test]
async fn remote_control_attaches_goat_turn_only_when_resolved_host_is_confirmed_local() {
    let local = test_local_hostname();
    let short = local.strip_suffix(".local").unwrap_or(&local).to_owned();
    let h = |id: &str, name: Option<&str>, is_loc: Option<bool>| json!({ "id": id, "deviceName": name, "isLocal": is_loc, "online": true, "remoteControlEnabled": true });
    let rf = json!({ "hosts": [h("host-remote", Some("office-mac"), None), h("host-local", Some(&local), None)] });
    let lf = json!({ "hosts": [h("host-local", Some(&short), None), h("host-remote", Some("office-mac"), None)] });
    let un = json!({ "hosts": [h("host-mystery", None, None)] });
    let dup = json!({ "hosts": [h("host-local-a", Some(&local), None), h("host-local-b", Some(&local), None)] });
    let cases = [
        ("unset-rem", rf.clone(), None, false),
        ("unset-unk", un, None, false),
        ("unset-dup", dup, None, false),
        ("unset-loc", lf.clone(), None, true),
        ("loc-kw", rf.clone(), Some("local"), true),
        ("loc-name", rf.clone(), Some(local.as_str()), true),
        ("loc-id", rf, Some("host-local"), true),
        ("rem-name", lf.clone(), Some("office-mac"), false),
        ("rem-id", lf.clone(), Some("host-remote"), false),
        ("rem-kw", lf, Some("remote"), false),
    ];
    for (label, hosts, configured_host, expect_turn) in cases {
        let (_dir, mut remote, mut client, session) =
            start_remote(Some(hosts), configured_host).await;
        let id = new_goat_turn();
        let first = prompt_in(&mut client, &session, "check", &id).await;
        let submit = remote.submitted().await;
        assert_eq!(told(&submit).contains(&id), expect_turn, "{label}");
        remote.ack(&submit);
        remote.draft("working ");
        let is_chunk = |m: Value| m["params"]["update"]["sessionUpdate"] == "agent_message_chunk";
        while !is_chunk(client.read_msg().await) {}
        let steer = prompt_in(&mut client, &session, "also check", &id).await;
        let steer_submit = remote.submitted().await;
        assert_eq!(told(&steer_submit).contains(&id), expect_turn, "{label}");
        remote.ack(&steer_submit);
        remote.draft("done");
        remote.now("idle");
        remote.turn_end("completed");
        assert_eq!(answers(&mut client, &[first, steer]).await.0.len(), 2);
        client.shutdown().await;
        remote.server.abort();
    }
    let rem_h = json!({ "hosts": [h("host-remote", Some("office-mac"), Some(false))] });
    let (_d, rem_only, mut client, session) = start_remote(Some(rem_h), Some("local")).await;
    let turn = prompt_in(&mut client, &session, "check", &new_goat_turn()).await;
    assert_eq!(answers(&mut client, &[turn]).await.0.len(), 1);
    assert_eq!(rem_only.called("sessions.create"), 0);
    client.shutdown().await;
    rem_only.server.abort();
}
