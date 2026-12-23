//! Cloud agent requests are closed and bounded, answers stay open to newer builds.

use goat2_contracts::*;
use serde_json::{Value, json};

fn frame(request: Value) -> Result<ClientFrame, String> {
    serde_json::from_value(json!({
        "type": "cloud_agent", "reqId": "r", "clientRequestId": "c", "request": request,
    }))
    .map_err(|e| e.to_string())
}

fn spawn(extra: Value) -> Value {
    let mut input = json!({"providerId": "devinCloud", "prompt": "Go", "repos": []});
    for (key, value) in extra.as_object().unwrap() {
        input[key] = value.clone();
    }
    json!({"kind": "spawn", "input": input})
}

/// A remote's address can hold a credential. It is gone as soon as the request is read.
#[test]
fn a_remote_address_is_read_without_its_credential() {
    for (sent, read) in [
        ("https://github.com/a/b.git", "https://github.com/a/b.git"),
        ("https://me:secret@github.com/a/b", "https://github.com/a/b"),
        (
            "https://secret@github.com/a/b?token=secret#secret",
            "https://github.com/a/b",
        ),
        (
            "ssh://git:secret@github.com:22/a/b",
            "ssh://github.com:22/a/b",
        ),
        ("git@github.com:a/b.git", "git@github.com:a/b.git"),
        ("me:secret@github.com:a/b", "github.com:a/b"),
        ("/srv/git/b", "/srv/git/b"),
    ] {
        let target = serde_json::json!({ "remoteUrl": sent });
        let target: goat2_contracts::CloudAgentRepoTarget = serde_json::from_value(target).unwrap();
        assert_eq!(target.remote_url.as_deref(), Some(read), "{sent}");
    }
}

#[test]
fn requests_are_closed_and_bounded() {
    let repo = json!({"remoteUrl": "https://github.com/a/b"});
    let many = vec![repo.clone(); CLOUD_AGENT_MAX_REPOS + 1];
    let preflight = |repos: Value| json!({"kind": "preflight", "input": {"providerId": "grokCloud", "repos": repos}});
    assert!(frame(preflight(json!([repo]))).is_ok());
    assert!(
        frame(spawn(
            json!({"model": "a-model-nobody-knows", "vmPreset": "new"})
        ))
        .is_ok()
    );
    let refused = [
        json!({"kind": "overview", "extra": 1}),
        json!({"kind": "unheard"}),
        preflight(json!([])),
        preflight(json!(many)),
        preflight(json!([{"remoteUrl": "x", "token": "t"}])),
        spawn(json!({"providerId": "otherCloud"})),
        spawn(json!({"prompt": "  "})),
        spawn(json!({"prompt": "x".repeat(CLOUD_AGENT_MAX_PROMPT + 1)})),
        spawn(json!({"maxCostCents": 0})),
        spawn(json!({"maxCostCents": null})),
        spawn(json!({"repos": many})),
        json!({"kind": "sessions", "limit": 0}),
        json!({"kind": "sessions", "limit": CLOUD_AGENT_MAX_PAGE + 1}),
        json!({"kind": "session", "id": ""}),
        json!({"kind": "control", "id": "s", "control": {"kind": "sleep", "force": true}}),
        json!({"kind": "invalidatePreflight", "reason": "because"}),
    ];
    for request in refused {
        assert!(frame(request.clone()).is_err(), "{request}");
    }
}

/// A remote's address can hold a credential, so a refused frame never repeats what it held.
#[test]
fn a_refused_frame_does_not_echo_its_input() {
    let secret = "https://user:hunter2@github.com/a/b";
    let request = json!({"kind": "preflight", "input": {
        "providerId": "claudeCloud", "repos": [{"remoteUrl": secret, "x": 1}],
    }});
    let error = frame(request).unwrap_err();
    assert!(!error.contains("hunter2"), "{error}");
}

#[test]
fn only_a_start_and_a_control_are_keyed_writes() {
    let request = |value: Value| match frame(value).unwrap() {
        ClientFrame::CloudAgent { request, .. } => (request.is_write(), request.needs_operate()),
        other => panic!("{other:?}"),
    };
    assert_eq!(request(spawn(json!({}))), (true, true));
    let control = json!({"kind": "control", "id": "s", "control": {"kind": "stop"}});
    assert_eq!(request(control), (true, true));
    let invalidate = json!({"kind": "invalidatePreflight", "reason": "refresh"});
    assert_eq!(request(invalidate), (false, true));
    for read in [
        json!({"kind": "overview"}),
        json!({"kind": "sessions"}),
        json!({"kind": "session", "id": "s", "refresh": true}),
    ] {
        assert_eq!(request(read), (false, false));
    }
}

#[test]
fn answers_keep_values_of_a_newer_build() {
    let session = json!({
        "id": "s", "providerId": "newCloud", "providerInstanceId": "i", "lifecycle": "hibernating",
        "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-24T00:00:00Z",
    });
    let state: CloudAgentSessionState = serde_json::from_value(session.clone()).unwrap();
    assert_eq!(
        state.lifecycle,
        CloudAgentLifecycle::Unknown("hibernating".into())
    );
    assert!(!state.lifecycle.is_active());
    assert_eq!(serde_json::to_value(&state).unwrap(), session);
}

/// The request is boxed: a peer's settings command holds a frame by value on a small stack.
#[test]
fn the_frame_stays_small() {
    assert_eq!(
        std::mem::size_of::<Box<CloudAgentRequest>>(),
        std::mem::size_of::<usize>()
    );
    let ClientFrame::CloudAgent { request, .. } = frame(json!({"kind": "overview"})).unwrap()
    else {
        panic!("not a cloud agent frame")
    };
    assert_eq!(
        std::mem::size_of_val(&request),
        std::mem::size_of::<usize>()
    );
}
