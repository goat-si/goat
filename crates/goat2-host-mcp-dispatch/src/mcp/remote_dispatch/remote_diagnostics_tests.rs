//! Peer side of remote host.diagnostics (lane goat2_c3a_remote_mcp_3_handlers).

use super::*;

fn diagnostics_host(dir: &std::path::Path) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    Host::open(
        crate::core::HostOptions::new(
            dir.to_path_buf(),
            1,
            "ui-token".into(),
            dir.display().to_string(),
        ),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

fn asking_peer() -> Peer {
    Peer {
        node_id: "peer-a".into(),
        name: "peer-a".into(),
    }
}

fn longest_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => items
            .iter()
            .filter_map(longest_text)
            .max_by_key(String::len),
        Value::Object(map) => map
            .values()
            .filter_map(longest_text)
            .max_by_key(String::len),
        _ => None,
    }
}

/// The owning machine redacts its snapshot with its own live values before it leaves for another
/// machine: a value registered here never appears in the answer.
#[tokio::test]
async fn a_peer_read_of_diagnostics_is_redacted_with_this_machines_values() {
    let dir = tempfile::tempdir().unwrap();
    let host = diagnostics_host(dir.path());
    let peer = asking_peer();
    let read = || {
        handle_remote_diagnostics(
            &host,
            &peer,
            ThreadId::new("caller".to_owned()),
            Some(true),
            Some(20),
            None,
            None,
        )
    };
    let SurfaceResult::Ok { value: plain, .. } = read().await else {
        panic!("diagnostics answer");
    };
    let planted = longest_text(&plain)
        .filter(|s| s.len() >= 8)
        .expect("the snapshot carries some text");
    let _live = host
        .inner
        .secrets
        .approval_values()
        .register(&planted)
        .expect("registered");
    let SurfaceResult::Ok {
        value: redacted, ..
    } = read().await
    else {
        panic!("diagnostics answer");
    };
    assert!(
        !redacted.to_string().contains(&planted),
        "the planted value left the machine: {redacted}"
    );
    host.shutdown().await;
}

/// The peer checks the options it gets again: an unknown log level is refused.
#[tokio::test]
async fn a_peer_read_of_diagnostics_checks_its_options() {
    let dir = tempfile::tempdir().unwrap();
    let host = diagnostics_host(dir.path());
    for (level, limit) in [(Some("loud"), Some(5)), (None, Some(0))] {
        let answer = handle_remote_diagnostics(
            &host,
            &asking_peer(),
            ThreadId::new("caller".to_owned()),
            None,
            limit,
            level.map(str::to_owned),
            None,
        )
        .await;
        match answer {
            SurfaceResult::Error { error } => assert_eq!(error.reason, "invalid_params"),
            other => panic!("expected invalid_params, got {other:?}"),
        }
    }
    host.shutdown().await;
}
