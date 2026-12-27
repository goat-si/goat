use goat2_contracts::{ClientFrame, ProjectServersReply};
use serde::Serialize;
use serde_json::{Value, json};

use super::view::loopback_address;
use super::*;
use crate::contract_verify::validate_phone_client_frame;

const FIXTURE: &str = include_str!("../../../tests/fixtures/project-servers.json");
const HOST_REPLY: &str = include_str!(
    "../../../../goat2-contracts/tests/fixtures/host_frame/command_result_project_servers.json"
);

fn cases(key: &str) -> Vec<Value> {
    let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture");
    let cases = fixture[key].as_array().expect("cases").clone();
    assert!(!cases.is_empty(), "{key}");
    cases
}

fn outcome<T: Serialize>(result: Result<T, ProjectServersError>) -> Value {
    match result {
        Ok(data) => json!({ "data": data }),
        Err(refused) => json!({ "error": refused.code() }),
    }
}

fn full() -> ProjectServersAccess {
    ProjectServersAccess {
        can_operate: true,
        can_write_settings: true,
    }
}

#[test]
fn every_shared_case_holds() {
    for case in cases("available") {
        let shown = project_servers_available(&case["status"].to_string());
        assert_eq!(json!(shown), case["expect"], "{case}");
    }
    for case in cases("requests") {
        let built = project_server_request(&case["step"].to_string());
        assert_eq!(outcome(built), case["expect"], "{}", case["step"]);
    }
    for case in cases("projections") {
        let access = ProjectServersAccess {
            can_operate: case["access"]["canOperate"] == true,
            can_write_settings: case["access"]["canWriteSettings"] == true,
        };
        let shown = project_servers(&case["reply"].to_string(), access);
        assert_eq!(outcome(shown), case["expect"], "{}", case["name"]);
    }
    for case in cases("logs") {
        let shown = project_server_logs(&case["reply"].to_string());
        assert_eq!(outcome(shown), case["expect"], "{}", case["name"]);
    }
    for case in cases("failures") {
        let failure = project_server_failure(case["code"].as_str());
        assert_eq!(json!(failure), case["expect"], "{case}");
    }
}

/// The scopes in the host's own table for a frame, when it lets owner phones send it.
fn owner_scopes(policy: &str, method: &str) -> Vec<String> {
    let variant: String = (method.split('_'))
        .map(|word| word[..1].to_uppercase() + &word[1..])
        .collect();
    let arm = (policy.split_once(&format!("ClientFrame::{variant} {{")))
        .unwrap_or_else(|| panic!("the host has no policy for {method}"))
        .1;
    let decision = arm.split_once("PhoneFramePolicy::").expect("a policy").1;
    let scopes = decision.strip_prefix("OwnerScopes(&[").expect(method);
    let scopes = scopes.split_once(']').expect("an end").0;
    (scopes.split('"').skip(1).step_by(2))
        .map(str::to_owned)
        .collect()
}

/// Read from the host's source, because a phone build does not contain the host.
#[test]
fn the_host_lets_an_owner_phone_send_every_command() {
    let policy = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../goat2-host-ws/src/ws/phone_policy.rs"
    );
    let policy = std::fs::read_to_string(policy).expect("the host's policy");
    let mut methods = std::collections::BTreeSet::new();
    for case in cases("requests") {
        let Ok(command) = project_server_request(&case["step"].to_string()) else {
            continue;
        };
        let check = validate_phone_client_frame(command.method, &command.params.to_string());
        assert!(check.valid, "{}: {check:?}", command.method);
        let on_host = owner_scopes(&policy, command.method);
        assert_eq!(check.required_scopes, on_host, "{}", command.method);
        methods.insert(command.method);
    }
    assert_eq!(methods.len(), 5);
}

/// The contract is the judge of what goes on the wire, not this module's own types.
#[test]
fn every_request_is_a_frame_of_the_contract() {
    for case in cases("requests") {
        let Ok(command) = project_server_request(&case["step"].to_string()) else {
            continue;
        };
        let mut frame = command.params;
        frame["type"] = json!(command.method);
        frame["reqId"] = json!("r1");
        frame["clientRequestId"] = json!("c1");
        let read: ClientFrame = serde_json::from_value(frame.clone()).expect("a client frame");
        assert_eq!(serde_json::to_value(&read).expect("json"), frame);
    }
}

#[test]
fn the_reply_of_a_host_is_read_without_loss() {
    let frame: Value = serde_json::from_str(HOST_REPLY).expect("fixture");
    let reply = &frame["value"]["projectServers"];
    let typed: ProjectServersReply = serde_json::from_value(reply.clone()).expect("contract");
    let shown = project_servers(&reply.to_string(), full()).expect("projection");
    assert_eq!(shown.servers.len(), typed.servers.len());
    for (shown, sent) in shown.servers.iter().zip(&typed.servers) {
        assert_eq!(shown.id, sent.server.server_id);
        assert_eq!(json!(shown.status), json!(sent.server.status));
        assert_eq!(shown.keep_running, sent.keep_running);
        assert_eq!(shown.exit_code, sent.exit_code);
        assert_eq!(shown.url.as_deref(), Some(sent.server.url.as_str()));
    }
    assert_eq!(
        project_server_logs(&reply.to_string()).expect("logs").text,
        "ready"
    );
}

#[test]
fn only_a_loopback_address_is_shown() {
    for (url, shown) in [
        ("http://127.0.0.1:19001/", true),
        ("http://127.8.9.1:3000/app", true),
        ("http://localhost:19001/", true),
        ("http://[::1]:19001/", true),
        ("http://localhost.example.com:19001/", false),
        ("http://user:pass@127.0.0.1:19001/", false),
        ("http://192.168.0.4:19001/", false),
        ("javascript:alert(1)", false),
        ("", false),
    ] {
        assert_eq!(loopback_address(url).is_some(), shown, "{url}");
    }
}

#[test]
fn the_logs_keep_a_bounded_end() {
    let reply = |logs: String| json!({ "servers": [], "logs": logs }).to_string();
    let many: String = (0..LOG_LINES + 5).map(|n| format!("line {n}\n")).collect();
    let shown = project_server_logs(&reply(many)).expect("logs");
    assert!(shown.is_cut);
    assert_eq!(shown.text.lines().count(), LOG_LINES);
    assert_eq!(shown.text.lines().next(), Some("line 5"));

    // One endless line is cut too, between two characters.
    let shown = project_server_logs(&reply("\u{d55c}".repeat(LOG_BYTES))).expect("logs");
    assert!(shown.is_cut);
    assert!(shown.text.len() <= LOG_BYTES && shown.text.len() > LOG_BYTES - 4);
    assert!(shown.text.chars().all(|c| c == '\u{d55c}'));

    // An escape sequence that never ends takes nothing else with it than itself.
    for unfinished in ["\u{1b}", "\u{1b}[", "\u{1b}[12", "\u{1b}]0;title"] {
        let shown = project_server_logs(&reply(format!("ok\n{unfinished}"))).expect("logs");
        assert_eq!(shown.text, "ok", "{unfinished:?}");
    }
}

#[test]
fn an_error_never_repeats_the_input() {
    let secret = "s3cr3t-value";
    let broken = format!("{{\"servers\":[{{\"name\":\"{secret}\"}}]}}");
    let refused = project_servers(&broken, full()).expect_err("incomplete");
    assert!(!refused.to_string().contains(secret));
    let step = format!("{{\"kind\":\"{secret}\"}}");
    let refused = project_server_request(&step).expect_err("unknown step");
    assert!(!refused.to_string().contains(secret));
    let long = " ".repeat(MAX_INPUT_BYTES + 1);
    assert!(project_servers(&long, full()).is_err());
}
