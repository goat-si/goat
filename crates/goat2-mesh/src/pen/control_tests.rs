use super::super::home::PenChannel;
use super::super::key::encode_key32;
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

/// A control socket stand-in for ops: answers the register line, then for each op line it reads, writes the next
/// scripted lines (an answer and any events after it), and records the op lines it read.
fn op_node(
    script: Vec<Vec<String>>,
) -> (
    tokio::io::DuplexStream,
    tokio::sync::mpsc::UnboundedReceiver<String>,
) {
    let (a, b) = tokio::io::duplex(1 << 16);
    let (seen_tx, seen) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut r = BufReader::new(b);
        let mut line = String::new();
        r.read_line(&mut line).await.unwrap();
        r.get_mut()
            .write_all(b"{\"t\":\"registered\",\"id\":\"r1\",\"name\":\"goat2\",\"port\":1}\n")
            .await
            .unwrap();
        for lines in script {
            let mut op = String::new();
            if r.read_line(&mut op).await.unwrap() == 0 {
                return;
            }
            let _ = seen_tx.send(op);
            for l in lines {
                r.get_mut()
                    .write_all(format!("{l}\n").as_bytes())
                    .await
                    .unwrap();
            }
        }
        let mut rest = String::new();
        let _ = r.read_line(&mut rest).await;
    });
    (a, seen)
}

const KEY: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
const ID: &str = "dddddddddddddddddddddddddd";

/// The ops are the contract's exact lines, answered in order; invite events reach the events channel.
#[tokio::test]
async fn ops_send_the_contract_lines_and_read_their_answers_in_order() {
    let (s, mut seen) = op_node(vec![
        vec![r#"{"t":"clients","gen":3}"#.into()],
        vec![
            r#"{"t":"invite","id":"0Fh_z1uKAGoODu_-"}"#.into(),
            r#"{"t":"invite-exhausted","id":"0Fh_z1uKAGoODu_-"}"#.into(),
            r#"{"t":"invite-burned","id":"0Fh_z1uKAGoODu_-"}"#.into(),
        ],
        vec![r#"{"t":"invite-cancelled","id":"0Fh_z1uKAGoODu_-","was":"burned"}"#.into()],
    ]);
    let mut reg = register_on(s, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    reg.set_clients(3, &[(ID.into(), KEY.into())])
        .await
        .unwrap();
    let line: serde_json::Value = serde_json::from_str(&seen.recv().await.unwrap()).unwrap();
    assert_eq!(
        line,
        serde_json::json!({"op":"service.clients","gen":3,"clients":[{"id":ID,"noisePub":KEY}]})
    );
    reg.invite("0Fh_z1uKAGoODu_-", &[0x22; 32], 1_800_000_000_000)
        .await
        .unwrap();
    let line: serde_json::Value = serde_json::from_str(&seen.recv().await.unwrap()).unwrap();
    assert_eq!(line["op"], "service.invite");
    assert_eq!(line["psk"], encode_key32(&[0x22; 32]));
    assert_eq!(line["expiresAt"], 1_800_000_000_000u64);
    assert_eq!(
        reg.events.recv().await,
        Some(RegistrationEvent::InviteExhausted {
            id: "0Fh_z1uKAGoODu_-".into()
        })
    );
    assert_eq!(
        reg.events.recv().await,
        Some(RegistrationEvent::InviteBurned {
            id: "0Fh_z1uKAGoODu_-".into()
        })
    );
    assert_eq!(
        reg.cancel_invite("0Fh_z1uKAGoODu_-").await,
        Ok(InviteWas::Burned)
    );
}

/// A refusal changes nothing and never echoes the line (it can hold a psk); bad input never reaches the node.
#[tokio::test]
async fn a_refused_op_shows_no_psk_and_invalid_ops_are_not_sent() {
    let (s, mut seen) = op_node(vec![vec![
        r#"{"t":"refused","op":"service.invite","id":"0Fh_z1uKAGoODu_-","reason":"psk IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI is bad"}"#.into(),
    ]]);
    let reg = register_on(s, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    assert_eq!(reg.set_clients(0, &[]).await, Err(OpError::Invalid("gen")));
    let nine: Vec<_> = (0..9).map(|_| (ID.to_owned(), KEY.to_owned())).collect();
    assert_eq!(
        reg.set_clients(1, &nine).await,
        Err(OpError::Invalid("clients"))
    );
    assert_eq!(
        reg.invite("short", &[0x22; 32], 1).await,
        Err(OpError::Invalid("invite id"))
    );
    let e = reg
        .invite("0Fh_z1uKAGoODu_-", &[0x22; 32], 1)
        .await
        .unwrap_err();
    assert_eq!(e, OpError::Refused);
    assert!(!format!("{e} {e:?}").contains("IiIi"));
    // only the one valid op reached the node
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&seen.recv().await.unwrap()).unwrap()["op"],
        "service.invite"
    );
}

/// An op answered by nothing in time leaves the registration broken: a late answer is never read as a later op's.
#[tokio::test(start_paused = true)]
async fn an_unanswered_op_breaks_the_registration() {
    let (s, _seen) = op_node(vec![vec![]]);
    let reg = register_on(s, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    assert_eq!(reg.set_clients(1, &[]).await, Err(OpError::Timeout));
    assert_eq!(reg.set_clients(2, &[]).await, Err(OpError::Closed));
}

/// cc-03 P2 on 59980607fed: an op whose caller gave up after its line went out (here an outer timeout drops the
/// future) leaves the registration broken; the late answer is never read as the next op's. Before the fix the next
/// invite returned Ok from the late answer although the node refused it.
#[tokio::test]
async fn a_dropped_op_breaks_the_registration_and_never_lends_its_answer() {
    let (a, b) = tokio::io::duplex(1 << 16);
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let mut r = BufReader::new(b);
        let mut line = String::new();
        r.read_line(&mut line).await.unwrap();
        r.get_mut()
            .write_all(b"{\"t\":\"registered\",\"id\":\"r1\",\"name\":\"goat2\",\"port\":1}\n")
            .await
            .unwrap();
        let mut op = String::new();
        r.read_line(&mut op).await.unwrap();
        let _ = release_rx.await;
        r.get_mut()
            .write_all(b"{\"t\":\"invite\",\"id\":\"0Fh_z1uKAGoODu_-\"}\n")
            .await
            .unwrap();
        // whatever comes next is refused
        loop {
            let mut next = String::new();
            if r.read_line(&mut next).await.unwrap_or(0) == 0 {
                return;
            }
            r.get_mut()
                .write_all(b"{\"t\":\"refused\",\"op\":\"service.invite\",\"reason\":\"no\"}\n")
                .await
                .unwrap();
        }
    });
    let reg = register_on(a, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    let gave_up = tokio::time::timeout(
        Duration::from_millis(50),
        reg.invite("0Fh_z1uKAGoODu_-", &[0x22; 32], 1_800_000_000_000),
    )
    .await;
    assert!(
        gave_up.is_err(),
        "the caller gave up after the line went out"
    );
    let _ = release_tx.send(());
    assert_eq!(
        reg.invite("0Fh_z1uKAGoODu_-", &[0x22; 32], 1_800_000_000_000)
            .await,
        Err(OpError::Closed)
    );
}

/// A refusal naming another op is not this op's answer: the registration breaks.
#[tokio::test]
async fn a_refusal_of_another_op_breaks_the_registration() {
    let (s, _seen) = op_node(vec![vec![
        r#"{"t":"refused","op":"service.clients","reason":"no"}"#.into(),
    ]]);
    let reg = register_on(s, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    assert_eq!(
        reg.invite("0Fh_z1uKAGoODu_-", &[0x22; 32], 1).await,
        Err(OpError::Unexpected)
    );
    assert_eq!(reg.set_clients(1, &[]).await, Err(OpError::Closed));
}

/// v1.7: the invite answer hands back the node's direct candidates. An older node's answer has none, and an entry that
/// is not canonical ip:port is dropped, so the host only ever puts addresses it can check again into a QR.
#[tokio::test]
async fn the_invite_answer_hands_back_the_nodes_direct_candidates() {
    let (s, _seen) = op_node(vec![
        vec![r#"{"t":"invite","id":"0Fh_z1uKAGoODu_-"}"#.into()],
        vec![
            r#"{"t":"invite","id":"1Fh_z1uKAGoODu_-","direct":["100.101.1.2:47021","[fd7a:115c:a1e0::9]:47021","10.01.2.3:1","host:1",7,"10.1.2.3:47021"]}"#
                .into(),
        ],
        vec![r#"{"t":"invite","id":"2Fh_z1uKAGoODu_-","direct":"10.1.2.3:47021"}"#.into()],
    ]);
    let reg = register_on(s, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    assert_eq!(
        reg.invite("0Fh_z1uKAGoODu_-", &[0x22; 32], 1_800_000_000_000)
            .await,
        Ok(vec![])
    );
    assert_eq!(
        reg.invite("1Fh_z1uKAGoODu_-", &[0x22; 32], 1_800_000_000_000)
            .await,
        Ok(vec![
            "100.101.1.2:47021".to_owned(),
            "[fd7a:115c:a1e0::9]:47021".to_owned(),
            "10.1.2.3:47021".to_owned(),
        ])
    );
    assert_eq!(
        reg.invite("2Fh_z1uKAGoODu_-", &[0x22; 32], 1_800_000_000_000)
            .await,
        Ok(vec![])
    );
}

/// Pen v1.8: service.clients.vouch names the list applied. A node older than 1.8 answers an unknown op with a refusal
/// that names no op; it is this op's answer (the node answers every op in order), so the vouch is refused and the
/// registration stays usable: an updated host never breaks an older node's registration by vouching.
#[tokio::test]
async fn a_vouch_sends_the_contract_line_and_an_older_nodes_unknown_op_refusal_leaves_the_registration_usable()
 {
    let (s, mut seen) = op_node(vec![
        vec![r#"{"t":"vouched","gen":3}"#.into()],
        vec![r#"{"t":"refused","op":"","reason":"unknown op"}"#.into()],
        vec![r#"{"t":"clients","gen":4}"#.into()],
    ]);
    let reg = register_on(s, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    assert_eq!(reg.vouch_clients(3).await, Ok(()));
    let line: serde_json::Value = serde_json::from_str(&seen.recv().await.unwrap()).unwrap();
    assert_eq!(
        line,
        serde_json::json!({"op":"service.clients.vouch","gen":3})
    );
    assert_eq!(reg.vouch_clients(4).await, Err(OpError::Refused));
    seen.recv().await.unwrap();
    assert_eq!(reg.set_clients(4, &[]).await, Ok(()));
    assert_eq!(reg.vouch_clients(0).await, Err(OpError::Invalid("gen")));
}

#[tokio::test]
async fn relay_usage_reads_counted_paths_and_rejects_incomplete_data() {
    let id = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let reply = serde_json::json!({"trafficReading":1,"members":[
        {"nodeId":id,"self":false,"traffic24h":{"in":19,"out":23,"relays":[
            {"url":"direct","in":10,"out":10},
            {"url":"https://private.example","in":5,"out":2},
            {"url":"","in":4,"out":11}]}},
        {"nodeId":"cccccccccccccccccccccccccc","self":false},
        {"nodeId":"dddddddddddddddddddddddddd","self":true},
        {"nodeId":"eeeeeeeeeeeeeeeeeeeeeeeeee","self":false,"traffic24h":{"in":2,"out":3,"relays":[{"url":"direct","in":2,"out":3}]}}],
        "revoked":[{"nodeId":"ffffffffffffffffffffffffff"}]});
    let (s, request, _hold) = fake_node(vec![reply.to_string()]);
    let got = relay_bytes_on(s).await.unwrap();
    assert_eq!(got[id], 22);
    assert_eq!(got["cccccccccccccccccccccccccc"], 0);
    assert_eq!(got["eeeeeeeeeeeeeeeeeeeeeeeeee"], 0);
    assert_eq!(got.len(), 3);
    assert_eq!(request.await.unwrap(), "{\"op\":\"ls\"}\n");
    for bad in [
        serde_json::json!({"members":[]}),
        serde_json::json!({"trafficReading":1}),
        serde_json::json!({"trafficReading":1,"members":[{"nodeId":id,"self":false,"traffic24h":{"in":0,"out":0,"relays":[{"url":"","in":-1,"out":0}]}}]}),
        serde_json::json!({"trafficReading":1,"members":[{"nodeId":id,"self":false,"traffic24h":{"in":9007199254740991u64,"out":1,"relays":[{"url":"","in":9007199254740991u64,"out":1}]}}]}),
        serde_json::json!({"trafficReading":1,"members":[{"nodeId":id,"self":false,"traffic24h":{"in":2,"out":0,"relays":[{"url":"","in":1,"out":0}]}}]}),
        serde_json::json!({"trafficReading":1,"members":[{"nodeId":id,"self":false},{"nodeId":id,"self":false}]}),
    ] {
        let (s, _request, _hold) = fake_node(vec![bad.to_string()]);
        assert!(relay_bytes_on(s).await.is_err());
    }
    let (s, _request, _hold) = fake_node(vec!["not json".into()]);
    assert!(relay_bytes_on(s).await.is_err());
    let (s, peer) = tokio::io::duplex(128);
    drop(peer);
    assert!(relay_bytes_on(s).await.is_err());
}

#[tokio::test]
async fn relay_usage_handles_100_peers_and_bounds_the_response() {
    let members: Vec<_> = (0..100)
        .map(|n| {
            let mut id = "a".repeat(24);
            id.push((b'a' + n / 26) as char);
            id.push((b'a' + n % 26) as char);
            serde_json::json!({"nodeId":id,"self":false})
        })
        .collect();
    let (s, _, _hold) = fake_node(vec![
        serde_json::json!({"trafficReading":1,"members":members}).to_string(),
    ]);
    assert_eq!(relay_bytes_on(s).await.unwrap().len(), 100);
    let (s, mut writer) = tokio::io::duplex(65536);
    tokio::spawn(async move {
        let _ = writer.write_all(&vec![b'x'; 4 * 1024 * 1024 + 1]).await;
    });
    assert!(relay_bytes_on(s).await.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn relay_usage_uses_local_channel_checked_control_socket() {
    let dir = scratch();
    std::fs::write(dir.join("channel"), "release\n").unwrap();
    let node = PenNode {
        dir: dir.clone(),
        channel: PenChannel::Release,
    };
    let listener = tokio::net::UnixListener::bind(node.socket_path()).unwrap();
    let task = tokio::spawn(async move {
        let (s, _) = listener.accept().await.unwrap();
        let mut r = BufReader::new(s);
        let mut request = String::new();
        r.read_line(&mut request).await.unwrap();
        assert_eq!(request, "{\"op\":\"ls\"}\n");
        r.get_mut()
            .write_all(b"{\"trafficReading\":1,\"members\":[]}\n")
            .await
            .unwrap();
    });
    assert!(relay_bytes_24h(&node).await.unwrap().is_empty());
    task.await.unwrap();
    let other = PenNode {
        channel: PenChannel::Dev,
        ..node
    };
    assert!(matches!(
        relay_bytes_24h(&other).await,
        Err(ControlError::Node(_))
    ));
    std::fs::remove_dir_all(dir).unwrap();
}
// docs/design/pen-lan-off.md: direct.set sends the contract line (mode, with the v1.12 lan beside it for older nodes)
// and reads the listener state and mode; a Pen older than v1.12 refuses the op, and an answer without direct is no
// answer.
#[tokio::test]
async fn direct_set_sends_the_contract_line_and_reads_the_state() {
    use goat2_contracts::DirectMode;
    let (s, req, _c) = fake_node(vec![r#"{"direct":"[::]:47021","directMode":"lan"}"#.into()]);
    assert_eq!(
        set_direct_on(s, DirectMode::Lan, soon()).await.unwrap(),
        DirectSetAnswer {
            direct: "[::]:47021".into(),
            mode: Some(DirectMode::Lan),
            direct_error: None,
        }
    );
    let req: serde_json::Value = serde_json::from_str(&req.await.unwrap()).unwrap();
    assert_eq!(
        req,
        serde_json::json!({"op":"direct.set","mode":"lan","lan":true})
    );

    // Tailnet: lan false beside it, so a node older than v1.16 goes relay only instead of opening the wildcard.
    let (s, req, _c) = fake_node(vec![
        r#"{"direct":"100.101.1.2:47021","directMode":"tailnet"}"#.into(),
    ]);
    let answer = set_direct_on(s, DirectMode::Tailnet, soon()).await.unwrap();
    assert_eq!(answer.mode, Some(DirectMode::Tailnet));
    let req: serde_json::Value = serde_json::from_str(&req.await.unwrap()).unwrap();
    assert_eq!(
        req,
        serde_json::json!({"op":"direct.set","mode":"tailnet","lan":false})
    );

    // A node older than v1.16 answers without directMode.
    let (s, _r, _c) = fake_node(vec![r#"{"direct":"off"}"#.into()]);
    assert_eq!(
        set_direct_on(s, DirectMode::Tailnet, soon()).await.unwrap(),
        DirectSetAnswer {
            direct: "off".into(),
            mode: None,
            direct_error: None,
        }
    );

    // Failed direct bind carries directError cleanly.
    let (s, _r, _c) = fake_node(vec![
        r#"{"direct":"failed","directMode":"tailnet","directError":"tailscale serve refused"}"#
            .into(),
    ]);
    assert_eq!(
        set_direct_on(s, DirectMode::Tailnet, soon()).await.unwrap(),
        DirectSetAnswer {
            direct: "failed".into(),
            mode: Some(DirectMode::Tailnet),
            direct_error: Some("tailscale serve refused".into()),
        }
    );

    let (s, _r, _c) = fake_node(vec![r#"{"error":"unknown op"}"#.into()]);
    assert!(matches!(
        set_direct_on(s, DirectMode::Off, soon()).await,
        Err(ControlError::Refused(_))
    ));
    let (s, _r, _c) = fake_node(vec![r#"{"ok":true}"#.into()]);
    assert!(matches!(
        set_direct_on(s, DirectMode::Off, soon()).await,
        Err(ControlError::Unexpected(_))
    ));
}

// TS-3 option C: join.code.relay sends the label (or "" to close) and reads whether the rendezvous is open and up; a
// Pen older than v1.17 refuses the op, and an answer of another type is no answer.
#[tokio::test]
async fn code_join_relay_sends_the_label_and_reads_open_and_up() {
    let (s, req, _c) = fake_node(vec![
        r#"{"t":"code-join-relay","open":true,"relays":2,"up":true}"#.into(),
    ]);
    assert_eq!(
        set_code_join_relay_on(s, Some("tail1234.ts.net/100.101.1.2"), soon())
            .await
            .unwrap(),
        (true, true)
    );
    let req: serde_json::Value = serde_json::from_str(&req.await.unwrap()).unwrap();
    assert_eq!(
        req,
        serde_json::json!({"op":"join.code.relay","label":"tail1234.ts.net/100.101.1.2"})
    );
    let (s, req, _c) = fake_node(vec![r#"{"t":"code-join-relay","open":false}"#.into()]);
    assert_eq!(
        set_code_join_relay_on(s, None, soon()).await.unwrap(),
        (false, false)
    );
    let req: serde_json::Value = serde_json::from_str(&req.await.unwrap()).unwrap();
    assert_eq!(req, serde_json::json!({"op":"join.code.relay","label":""}));
    let (s, _r, _c) = fake_node(vec![r#"{"error":"unknown op"}"#.into()]);
    assert!(matches!(
        set_code_join_relay_on(s, None, soon()).await,
        Err(ControlError::Refused(_))
    ));
    let (s, _r, _c) = fake_node(vec![r#"{"direct":"off"}"#.into()]);
    assert!(matches!(
        set_code_join_relay_on(s, Some("x/1"), soon()).await,
        Err(ControlError::Unexpected(_))
    ));
}
