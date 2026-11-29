use super::super::home::PenChannel;
use super::*;
use std::path::{Path, PathBuf};

/// A control socket stand-in: hands back the request line, then writes `answers` one per line and
/// waits for `hold` before closing.
fn fake_node(
    answers: Vec<String>,
) -> (
    tokio::io::DuplexStream,
    tokio::sync::oneshot::Receiver<String>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (a, b) = tokio::io::duplex(1 << 16);
    let (req_tx, req_rx) = tokio::sync::oneshot::channel();
    let (close_tx, close_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let mut r = BufReader::new(b);
        let mut req = String::new();
        r.read_line(&mut req).await.unwrap();
        let _ = req_tx.send(req);
        for l in answers {
            r.get_mut()
                .write_all(format!("{l}\n").as_bytes())
                .await
                .unwrap();
        }
        let _ = close_rx.await;
    });
    (a, req_rx, close_tx)
}

#[tokio::test]
async fn a_registration_sends_the_contract_line_and_reports_replacement() {
    let key = ServiceKey::from_bytes([0x11; 32]);
    let (s, req, _close) = fake_node(vec![
        r#"{"t":"registered","id":"r1","name":"goat2","port":4100}"#.into(),
        r#"{"t":"replaced","id":"r1"}"#.into(),
    ]);
    let mut reg = register_on(s, "goat2", 4100, &key).await.unwrap();
    let req: serde_json::Value = serde_json::from_str(&req.await.unwrap()).unwrap();
    assert_eq!(
        req,
        serde_json::json!({"op":"service.register","name":"goat2","port":4100,"key":"ERERERERERERERERERERERERERERERERERERERERERE"})
    );
    assert_eq!(reg.id, "r1");
    assert_eq!(
        reg.events.recv().await,
        Some(RegistrationEvent::Replaced { id: "r1".into() })
    );
    assert_eq!(reg.events.recv().await, None);
}

#[tokio::test]
async fn a_registration_ends_as_closed_when_the_node_closes() {
    let (s, _req, close) = fake_node(vec![
        r#"{"t":"registered","id":"r2","name":"goat2","port":1}"#.into(),
    ]);
    let mut reg = register_on(s, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    drop(close);
    assert_eq!(reg.events.recv().await, Some(RegistrationEvent::Closed));
}

#[tokio::test]
async fn a_refused_or_mismatched_answer_registers_nothing() {
    let (s, _r, _c) = fake_node(vec![r#"{"error":"a node holds at most 8 names"}"#.into()]);
    assert!(
        matches!(register_on(s, "goat2", 1, &ServiceKey::random()).await, Err(ControlError::Refused(e)) if e.contains("8 names"))
    );
    let (s, _r, _c) = fake_node(vec![
        r#"{"t":"registered","id":"r","name":"other","port":1}"#.into(),
    ]);
    assert!(matches!(
        register_on(s, "goat2", 1, &ServiceKey::random()).await,
        Err(ControlError::Unexpected(_))
    ));
}

fn scratch() -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "goat2-mesh-ctl-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[tokio::test]
async fn invalid_names_and_ports_never_reach_the_node() {
    let node = PenNode {
        dir: PathBuf::from("/nonexistent-goat2-pen"),
        channel: PenChannel::Release,
    };
    for (name, port) in [("pen", 1), ("Goat", 1), ("", 1), ("goat2", 0)] {
        assert!(
            matches!(
                register(&node, name, port, &ServiceKey::random()).await,
                Err(ControlError::Invalid(_))
            ),
            "{name} {port}"
        );
    }
}

// Review of 71fbc5a9a84, finding 1: a client of one channel never connects to the other channel's node,
// even when pointed at its folder; the socket is not even opened.
#[tokio::test]
async fn a_dev_client_never_connects_to_the_release_node() {
    let dir = scratch();
    std::fs::write(dir.join("channel"), "release\n").unwrap();
    let dev = PenNode {
        dir: dir.clone(),
        channel: PenChannel::Dev,
    };
    assert!(matches!(
        register(&dev, "goat2", 1, &ServiceKey::random()).await,
        Err(ControlError::Node(NodeError::OtherChannel { .. }))
    ));
    let rep = TrafficReport {
        node: "n".into(),
        relay: String::new(),
        bytes_in: 1,
        bytes_out: 1,
    };
    assert!(matches!(
        report_traffic(&dev, &rep).await,
        Err(ReportError::NotCounted(ControlError::Node(_)))
    ));
    let release = PenNode {
        dir: dir.clone(),
        channel: PenChannel::Release,
    };
    // The release client passes the channel check and only then fails at the (absent) socket.
    let err = register(&release, "goat2", 1, &ServiceKey::random())
        .await
        .err()
        .unwrap();
    assert!(!matches!(err, ControlError::Node(_)), "{err:?}");
    std::fs::remove_dir_all(Path::new(&dir)).unwrap();
}

// Review of 71fbc5a9a84, finding 4: an answer that echoes the request never puts the key into an error.
#[tokio::test]
async fn an_echoed_request_never_shows_the_key_in_an_error() {
    let key = ServiceKey::from_bytes([0x22; 32]);
    let text = key.text();
    let (s, _r, _c) = fake_node(vec![format!(
        r#"{{"op":"service.register","name":"goat2","port":1,"key":"{text}"}}"#
    )]);
    let err = register_on(s, "goat2", 1, &key).await.err().unwrap();
    assert!(
        !err.to_string().contains(&text) && !format!("{err:?}").contains(&text),
        "{err:?}"
    );
    // Nor a refusal that quotes it (review of 255739cc871, finding 2).
    let (s, _r, _c) = fake_node(vec![format!(r#"{{"error":"bad key {text}"}}"#)]);
    let err = register_on(s, "goat2", 1, &key).await.err().unwrap();
    assert!(matches!(err, ControlError::Refused(_)), "{err:?}");
    assert!(
        !err.to_string().contains(&text) && !format!("{err:?}").contains(&text),
        "{err:?}"
    );
}

fn report() -> TrafficReport {
    TrafficReport {
        node: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        relay: "https://r".into(),
        bytes_in: 5,
        bytes_out: 9,
    }
}

fn soon() -> Instant {
    Instant::now() + REPORT_DEADLINE
}

#[tokio::test]
async fn a_traffic_report_has_exactly_the_contract_members_and_needs_counted() {
    let (s, req, _c) = fake_node(vec![r#"{"t":"counted"}"#.into()]);
    report_on(s, &report(), soon()).await.unwrap();
    let req: serde_json::Value = serde_json::from_str(&req.await.unwrap()).unwrap();
    assert_eq!(
        req,
        serde_json::json!({"op":"traffic.report","node":"bbbbbbbbbbbbbbbbbbbbbbbbbb","relay":"https://r","in":5,"out":9})
    );
}

// Review of 71fbc5a9a84, finding 3: each outcome says what to do with the bytes.
#[tokio::test(start_paused = true)]
async fn a_report_says_whether_its_bytes_may_have_been_counted() {
    let (s, _r, _c) = fake_node(vec![r#"{"error":"unknown node"}"#.into()]);
    assert!(matches!(
        report_on(s, &report(), soon()).await,
        Err(ReportError::NotCounted(ControlError::Refused(_)))
    ));
    let (s, _r, close) = fake_node(vec![]);
    drop(close);
    assert!(matches!(
        report_on(s, &report(), soon()).await,
        Err(ReportError::MaybeCounted(_))
    ));
    let (s, _r, _hold) = fake_node(vec![]); // takes the line, never answers
    assert!(matches!(
        report_on(s, &report(), soon()).await,
        Err(ReportError::MaybeCounted(ControlError::Timeout))
    ));
    let (s, _r, _c) = fake_node(vec![r#"{"t":"other"}"#.into()]);
    assert!(matches!(
        report_on(s, &report(), soon()).await,
        Err(ReportError::MaybeCounted(_))
    ));
    // A socket that never takes the line: the deadline passes before it was written whole.
    let (a, _b) = tokio::io::duplex(8);
    assert!(matches!(
        report_on(a, &report(), soon()).await,
        Err(ReportError::NotCounted(ControlError::Timeout))
    ));
}
