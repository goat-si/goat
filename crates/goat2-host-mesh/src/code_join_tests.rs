//! Code joins against a scripted Pen control socket: the new machine's start / confirm / cancel, the answers' meaning,
//! the member's waiting list from join.code.watch and its answer.

use std::sync::Arc;
#[cfg(unix)]
use std::sync::Mutex;
#[cfg(unix)]
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(unix)]
use goat2_contracts::CodeJoinAnswerState;
use goat2_contracts::CodeJoinOutcome;
#[cfg(unix)]
use serde_json::Value;
use serde_json::json;
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

#[cfg(unix)]
use goat2_host_api::code_join_address::CodeJoinRefusal;
use goat2_host_api::code_join_address::CodeJoinTarget;

use super::*;

/// A release Pen node whose control socket answers with `script`: for each connection, the request line and every
/// later client line go to it, and what it returns is written back (one JSON line each).
#[cfg(unix)]
type Script = Arc<dyn Fn(&Value, usize) -> Vec<Value> + Send + Sync>;

#[cfg(unix)]
fn scripted_pen(script: Script) -> (tempfile::TempDir, Arc<Mutex<Vec<Value>>>) {
    // A Unix socket path is short (SUN_LEN): this socket's folder is under /tmp (the AGENTS.md exception for sockets).
    let dir = tempfile::Builder::new()
        .prefix("p10cj")
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::create_dir_all(dir.path().join("pen")).unwrap();
    std::fs::write(dir.path().join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(dir.path().join("pen/control.sock")).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (script, log) = (script.clone(), log.clone());
            tokio::spawn(async move {
                let (read, mut write) = tokio::io::split(stream);
                let mut lines = BufReader::new(read).lines();
                let mut n = 0;
                while let Ok(Some(line)) = lines.next_line().await {
                    let v: Value = serde_json::from_str(&line).unwrap();
                    log.lock().unwrap().push(v.clone());
                    for answer in script(&v, n) {
                        let mut bytes = serde_json::to_vec(&answer).unwrap();
                        bytes.push(b'\n');
                        if write.write_all(&bytes).await.is_err() {
                            return;
                        }
                    }
                    n += 1;
                }
            });
        }
    });
    (dir, seen)
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

#[test]
fn final_lines_map_to_outcomes() {
    let joined = outcome_of(&json!({"self": "n2", "members": [{}, {}]}));
    assert_eq!(
        (joined.outcome, joined.machines),
        (CodeJoinOutcome::Joined, Some(2))
    );
    for (text, want) in [
        (
            "declined: the other machine said no",
            CodeJoinOutcome::Declined,
        ),
        (
            "expired: nobody accepted in 10 minutes",
            CodeJoinOutcome::Expired,
        ),
        ("cancelled: the session closed", CodeJoinOutcome::Cancelled),
        (
            "the other machine closed the session",
            CodeJoinOutcome::Failed,
        ),
    ] {
        let r = outcome_of(&json!({"error": text}));
        assert_eq!(r.outcome, want, "{text}");
        assert_eq!(
            r.message.is_some(),
            want == CodeJoinOutcome::Failed,
            "{text}"
        );
    }
}

#[test]
fn waiting_requests_read_sorted_capped_and_skip_bad_rows() {
    let row = |id: &str, ms: i64| json!({"id": id, "name": "office-mac", "code": "042917", "fingerprint": "ab cd", "expiresAt": ms, "confirmed": true});
    let line = json!({"t": "code-joins", "requests": [
        row("BBBBBBBBBBBBBBBB", 1_800_000_002_000),
        row("AAAAAAAAAAAAAAAA", 1_800_000_001_000),
        {"id": "bad", "name": "x", "code": "1", "expiresAt": 1},
        row("CCCCCCCCCCCCCCCC", 1_800_000_003_000),
        row("DDDDDDDDDDDDDDDD", 1_800_000_004_000),
        row("EEEEEEEEEEEEEEEE", 1_800_000_005_000),
    ]});
    let got = requests_of(&line);
    let ids: Vec<&str> = got.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "AAAAAAAAAAAAAAAA",
            "BBBBBBBBBBBBBBBB",
            "CCCCCCCCCCCCCCCC",
            "DDDDDDDDDDDDDDDD"
        ]
    );
    assert_eq!(got[0].expires_at, "2027-01-15T08:00:01Z");
    assert!(got[0].confirmed);
}

#[cfg(unix)]
#[tokio::test]
async fn the_new_machine_starts_confirms_and_joins_on_the_channels_port() {
    let script: Script = Arc::new(|v, n| match (v["op"].as_str(), n) {
        (Some("join.code"), 0) => {
            vec![json!({"t": "code", "code": "042917", "node": "aaaaaaaaaaaaaaaaaaaaaaaaaa"})]
        }
        (Some("confirm"), 1) => {
            vec![json!({"self": "n2", "members": [{"nodeId": "a"}, {"nodeId": "n2"}]})]
        }
        _ => vec![json!({"error": "unexpected"})],
    });
    let (dir, seen) = scripted_pen(script);
    let joins = Arc::new(CodeJoins::default());
    let started = joins
        .start(
            dir.path(),
            at("100.64.0.20"),
            Some("office-mac".into()),
            Some("tail1234.ts.net/100.64.0.20".into()),
        )
        .await
        .unwrap();
    assert_eq!(started.code, "042917");
    assert_eq!(started.node_id, "aaaaaaaaaaaaaaaaaaaaaaaaaa");
    let done = joins.finish(&started.join_id, true).await.unwrap();
    assert_eq!(
        (done.outcome, done.machines),
        (CodeJoinOutcome::Joined, Some(2))
    );
    assert_eq!(
        seen.lock().unwrap().clone(),
        vec![
            json!({"op": "join.code", "address": "100.64.0.20:47021", "name": "office-mac", "rendezvous": "tail1234.ts.net/100.64.0.20"}),
            json!({"op": "confirm"}),
        ]
    );
    // A join finishes once.
    assert_eq!(
        joins.finish(&started.join_id, true).await.unwrap_err(),
        CodeJoinError::UnknownJoin
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_mismatch_cancels_and_pen_refusals_come_back_as_errors() {
    let script: Script = Arc::new(|v, _| match v["op"].as_str() {
        Some("join.code") if v["address"] == "100.64.0.99:47021" => {
            vec![
                json!({"error": "this node is already in a mesh with 3 members; goat2-pen leave first"}),
            ]
        }
        Some("join.code") => {
            vec![json!({"t": "code", "code": "000001", "node": "aaaaaaaaaaaaaaaaaaaaaaaaaa"})]
        }
        Some("cancel") => vec![json!({"error": "cancelled: this machine cancelled"})],
        _ => vec![],
    });
    let (dir, seen) = scripted_pen(script);
    let joins = Arc::new(CodeJoins::default());
    let started = joins
        .start(dir.path(), at("100.64.0.20"), None, None)
        .await
        .unwrap();
    let r = joins.finish(&started.join_id, false).await.unwrap();
    assert_eq!(r.outcome, CodeJoinOutcome::Cancelled);
    assert!(seen.lock().unwrap().contains(&json!({"op": "cancel"})));
    let refused = joins
        .start(dir.path(), at("100.64.0.99"), None, None)
        .await
        .unwrap_err();
    assert!(matches!(refused, CodeJoinError::Invalid(t) if t.contains("already in a mesh")));
}

#[tokio::test]
async fn without_pen_nothing_starts() {
    let dir = tempfile::tempdir().unwrap();
    let joins = Arc::new(CodeJoins::default());
    assert!(matches!(
        joins.start(dir.path(), at("100.64.0.20"), None, None).await,
        Err(CodeJoinError::Unavailable(_))
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn the_member_follows_waiting_machines_and_answers() {
    let script: Script = Arc::new(|v, _| match v["op"].as_str() {
        Some("join.code.watch") => vec![
            json!({"t": "code-joins", "requests": []}),
            json!({"t": "code-joins", "requests": [
                {"id": "AAAAAAAAAAAAAAAA", "name": "office-mac", "code": "042917", "fingerprint": "ab", "expiresAt": 1_800_000_001_000_i64, "confirmed": false}
            ]}),
        ],
        Some("join.code.answer") if v["accept"] == true => {
            vec![json!({"t": "code-join", "id": v["id"], "state": "accepted"})]
        }
        Some("join.code.answer") => {
            vec![json!({"t": "code-join", "id": v["id"], "state": "absent"})]
        }
        _ => vec![],
    });
    let (dir, _seen) = scripted_pen(script);
    let joins = Arc::new(CodeJoins::default());
    let changes = Arc::new(AtomicUsize::new(0));
    let counted = changes.clone();
    let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    assert!(joins.waiting(dir.path(), on_change.clone()).is_empty());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let list = loop {
        let list = joins.waiting(dir.path(), on_change.clone());
        if !list.is_empty() {
            break list;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the waiting machine never showed"
        );
        // discipline-allow: test-fixed-sleep bounded poll (10 s deadline) for the join state, never a fixed wait (moved unchanged from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(list[0].name, "office-mac");
    assert_eq!(list[0].code, "042917");
    assert!(changes.load(Ordering::SeqCst) >= 1);
    let yes = joins
        .answer(dir.path(), "AAAAAAAAAAAAAAAA", true)
        .await
        .unwrap();
    assert_eq!(yes.state, CodeJoinAnswerState::Accepted);
    let gone = joins
        .answer(dir.path(), "AAAAAAAAAAAAAAAA", false)
        .await
        .unwrap();
    assert_eq!(gone.state, CodeJoinAnswerState::Absent);
}

/// Review R1 P2: a confirmed join still waiting on the other machine can be cancelled from this machine.
#[cfg(unix)]
#[tokio::test]
async fn a_confirmed_join_can_be_cancelled_while_it_waits() {
    let script: Script = Arc::new(|v, _| match v["op"].as_str() {
        Some("join.code") => {
            vec![json!({"t": "code", "code": "000002", "node": "aaaaaaaaaaaaaaaaaaaaaaaaaa"})]
        }
        // "confirm" gets no answer: the other machine's person has not decided.
        _ => vec![],
    });
    let (dir, _seen) = scripted_pen(script);
    let joins = Arc::new(CodeJoins::default());
    let started = joins
        .start(dir.path(), at("100.64.0.20"), None, None)
        .await
        .unwrap();
    let waiting = {
        let (joins, id) = (joins.clone(), started.join_id.clone());
        tokio::spawn(async move { joins.finish(&id, true).await })
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !joins
        .confirmed
        .lock()
        .unwrap()
        .contains_key(&started.join_id)
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the confirm never started waiting"
        );
        // discipline-allow: test-fixed-sleep bounded poll (10 s deadline) for the join state, never a fixed wait (moved unchanged from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let again = joins.finish(&started.join_id, true).await.unwrap_err();
    assert!(matches!(again, CodeJoinError::Invalid(_)), "{again:?}");
    let cancel = joins.finish(&started.join_id, false).await.unwrap();
    assert_eq!(cancel.outcome, CodeJoinOutcome::Cancelled);
    let first = tokio::time::timeout(Duration::from_secs(10), waiting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(first.outcome, CodeJoinOutcome::Cancelled);
    assert_eq!(
        joins.finish(&started.join_id, false).await.unwrap_err(),
        CodeJoinError::UnknownJoin
    );
}

// TS-3 option C: both machines derive the same rendezvous label from their own tailscale status, the new machine also
// when it picked the peer's IPv6; without a MagicDNS name (an IPv4 alone is reused across tailnets) there is none.
#[test]
fn both_machines_derive_the_same_rendezvous_label() {
    use goat2_fleet::naming::{TailnetDevice, TailscaleRead};
    let mut joined = TailscaleRead::missing();
    joined.self_ipv4 = Some("100.101.1.2".into());
    joined.magic_dns = Some("win-box.tail1234.ts.net".into());
    let mut joiner = TailscaleRead::missing();
    joiner.magic_dns = Some("Office-Mac.Tail1234.ts.net.".into());
    joiner.peers = vec![TailnetDevice {
        host_name: "win-box".into(),
        dns_name: None,
        ips: vec![
            "100.101.1.2".parse().unwrap(),
            "fd7a:115c:a1e0::2".parse().unwrap(),
        ],
        online: true,
        os: "windows".into(),
    }];
    let want = Some("tail1234.ts.net/100.101.1.2".to_owned());
    assert_eq!(own_rendezvous(&joined), want);
    assert_eq!(rendezvous_toward(&joiner, ip("100.101.1.2")), want);
    assert_eq!(
        rendezvous_toward(&joiner, "fd7a:115c:a1e0::2".parse().unwrap()),
        want
    );
    assert_eq!(
        rendezvous_toward(&joiner, "fd7a:115c:a1e0::9".parse().unwrap()),
        None,
        "an IPv6 of no known peer"
    );
    joiner.magic_dns = None;
    assert_eq!(rendezvous_toward(&joiner, ip("100.101.1.2")), None);
    assert_eq!(
        rendezvous_label(Some("single-label"), "100.64.0.1".parse().unwrap()),
        None
    );
    assert_eq!(
        rendezvous_label(Some("a.b c.ts.net"), "100.64.0.1".parse().unwrap()),
        None
    );
    assert_eq!(
        rendezvous_label(
            Some("win.box.tail1234.ts.net"),
            "100.64.0.1".parse().unwrap()
        ),
        Some("tail1234.ts.net/100.64.0.1".into()),
        "a dot in the machine's own name changes nothing"
    );
    assert_eq!(
        rendezvous_label(Some("tail1234.ts.net"), "100.64.0.1".parse().unwrap()),
        None
    );
}

fn at(s: &str) -> CodeJoinTarget {
    CodeJoinTarget::Ip(ip(s))
}

/// The new machine's own `tailscale status` for the named-target rendezvous tests.
struct Status(TailscaleRead);

impl crate::identity::IdentityProbes for Status {
    fn tailscale(&self) -> TailscaleRead {
        self.0.clone()
    }
    fn system_full_name(&self) -> Option<String> {
        None
    }
    fn machine_label(&self) -> String {
        "office-mac".into()
    }
}

// TS-3 x TS-5: a code join by MagicDNS name toward a machine whose direct listener does not answer (Windows without a
// tailscale serve route, a firewalled listener) still meets it on the relays. The label comes from the peer this
// machine's own tailscale status lists under that name, with no DNS lookup, and equals the label the joined machine
// computes for itself; a name no peer carries gets none (the join stays direct only).
#[tokio::test]
async fn a_magicdns_target_gets_the_rendezvous_of_the_peer_with_that_name() {
    use goat2_fleet::naming::TailnetDevice;
    let mut joined = TailscaleRead::missing();
    joined.self_ipv4 = Some("100.101.1.2".into());
    joined.magic_dns = Some("win-box.tail1234.ts.net".into());
    let mut joiner = TailscaleRead::missing();
    joiner.magic_dns = Some("office-mac.tail1234.ts.net".into());
    joiner.peers = vec![
        TailnetDevice {
            host_name: "studio".into(),
            dns_name: Some("studio.tail1234.ts.net".into()),
            ips: vec![ip("100.101.1.9")],
            online: true,
            os: "macOS".into(),
        },
        TailnetDevice {
            host_name: "win-box".into(),
            dns_name: Some("win-box.tail1234.ts.net".into()),
            ips: vec![ip("fd7a:115c:a1e0::2"), ip("100.101.1.2")],
            online: true,
            os: "windows".into(),
        },
    ];
    let probes: Arc<dyn crate::identity::IdentityProbes> = Arc::new(Status(joiner.clone()));
    let target = goat2_host_api::code_join_address::parse_code_join_address(
        "Win-Box.Tail1234.ts.net.:47021",
    )
    .unwrap();
    let want = own_rendezvous(&joined);
    assert_eq!(want.as_deref(), Some("tail1234.ts.net/100.101.1.2"));
    assert_eq!(rendezvous_for(probes, &target).await, want);

    for unknown in [
        "laptop.tail1234.ts.net:47021",
        "win-box.other99.ts.net:47021",
    ] {
        let probes: Arc<dyn crate::identity::IdentityProbes> = Arc::new(Status(joiner.clone()));
        let target = goat2_host_api::code_join_address::parse_code_join_address(unknown).unwrap();
        assert_eq!(rendezvous_for(probes, &target).await, None, "{unknown}");
    }

    // A peer listed with an IPv6 only has no label: an IPv6 never names a rendezvous.
    let mut v6_only = joiner.clone();
    v6_only.peers[1].ips = vec![ip("fd7a:115c:a1e0::2")];
    let probes: Arc<dyn crate::identity::IdentityProbes> = Arc::new(Status(v6_only));
    assert_eq!(rendezvous_for(probes, &target).await, None);

    // An IPv4 outside 100.64.0.0/10 listed first is skipped, as the peer's own status read skips it.
    let mut odd = joiner.clone();
    odd.peers[1].ips = vec![ip("192.168.1.7"), ip("100.101.1.2")];
    let probes: Arc<dyn crate::identity::IdentityProbes> = Arc::new(Status(odd));
    assert_eq!(rendezvous_for(probes, &target).await, want);
}

/// The whole host path: `code_join_start` with a MagicDNS name sends Pen the name and the rendezvous label of the
/// peer listed under it, so Pen can meet that machine on the relays when its listener does not answer (Pen's side:
/// TestCodeJoinMagicDNSUnreachableUsesTheRendezvous and TestCodeJoinRefusesAMagicDNSRebinding).
#[cfg(unix)]
#[tokio::test]
async fn code_join_start_by_name_sends_the_peers_rendezvous() {
    use goat2_fleet::naming::TailnetDevice;
    let script: Script = Arc::new(|v, _| match v["op"].as_str() {
        Some("status") => {
            vec![json!({"name": "n2", "features": ["join.code.relay/1", "join.code.magicdns/1"]})]
        }
        Some("join.code") => {
            vec![json!({"t": "code", "code": "042917", "node": "aaaaaaaaaaaaaaaaaaaaaaaaaa"})]
        }
        _ => vec![json!({"error": "unexpected"})],
    });
    let (dir, seen) = scripted_pen(script);
    let mut joiner = TailscaleRead::missing();
    joiner.magic_dns = Some("office-mac.tail1234.ts.net".into());
    joiner.peers = vec![TailnetDevice {
        host_name: "win-box".into(),
        dns_name: Some("win-box.tail1234.ts.net".into()),
        ips: vec![ip("100.101.1.2")],
        online: true,
        os: "windows".into(),
    }];
    let joins = Arc::new(CodeJoins::default());
    let value = joins
        .start_value(
            dir.path(),
            Arc::new(Status(joiner)),
            "Win-Box.Tail1234.ts.net:47021",
            Some("office-mac".into()),
        )
        .await
        .unwrap();
    assert_eq!(value.code_join_started.unwrap().code, "042917");
    assert_eq!(
        seen.lock().unwrap().clone(),
        vec![
            json!({"op": "status"}),
            json!({"op": "join.code", "address": "win-box.tail1234.ts.net:47021", "name": "office-mac", "rendezvous": "tail1234.ts.net/100.101.1.2"}),
        ]
    );
}

#[cfg(unix)]
fn named(raw: &str) -> CodeJoinTarget {
    goat2_host_api::code_join_address::parse_code_join_address(raw).unwrap()
}

/// Pen v1.18: a MagicDNS name goes to Pen as `name:port` only after Pen's status lists join.code.magicdns/1 (here
/// without a rendezvous; a_magicdns_target_gets_the_rendezvous_of_the_peer_with_that_name covers the label).
#[cfg(unix)]
#[tokio::test]
async fn a_magicdns_name_is_sent_to_a_pen_that_lists_the_feature() {
    let script: Script = Arc::new(|v, _| match v["op"].as_str() {
        Some("status") => {
            vec![json!({"name": "n2", "features": ["join.code.relay/1", "join.code.magicdns/1"]})]
        }
        Some("join.code") => {
            vec![json!({"t": "code", "code": "042917", "node": "aaaaaaaaaaaaaaaaaaaaaaaaaa"})]
        }
        _ => vec![json!({"error": "unexpected"})],
    });
    let (dir, seen) = scripted_pen(script);
    let joins = Arc::new(CodeJoins::default());
    let started = joins
        .start(
            dir.path(),
            named("Studio.Tail1234.ts.net.:47022"),
            Some("office-mac".into()),
            None,
        )
        .await
        .unwrap();
    assert_eq!(started.code, "042917");
    assert_eq!(
        seen.lock().unwrap().clone(),
        vec![
            json!({"op": "status"}),
            json!({"op": "join.code", "address": "studio.tail1234.ts.net:47022", "name": "office-mac"}),
        ]
    );
}

/// An older Pen (no feature, no or a malformed features list) never gets the name; a Pen that cannot answer status
/// is unavailable; a Pen replaced by an older one after status refuses the name itself and nothing joins.
#[cfg(unix)]
#[tokio::test]
async fn a_magicdns_name_is_refused_without_the_feature() {
    for status in [
        json!({"name": "n2", "features": ["join.code.relay/1"]}),
        json!({"name": "n2"}),
        json!({"name": "n2", "features": "join.code.magicdns/1"}),
    ] {
        let answer = status.clone();
        let script: Script = Arc::new(move |v, _| match v["op"].as_str() {
            Some("status") => vec![answer.clone()],
            _ => vec![json!({"t": "code", "code": "042917", "node": "aaaaaaaaaaaaaaaaaaaaaaaaaa"})],
        });
        let (dir, seen) = scripted_pen(script);
        let joins = Arc::new(CodeJoins::default());
        let err = joins
            .start(
                dir.path(),
                named("studio.tail1234.ts.net:47021"),
                None,
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(
            err,
            CodeJoinError::Refused(CodeJoinRefusal::PenTooOld),
            "{status}"
        );
        assert_eq!(
            seen.lock().unwrap().clone(),
            vec![json!({"op": "status"})],
            "{status}"
        );
    }
    let script: Script = Arc::new(|v, _| match v["op"].as_str() {
        Some("status") => vec![json!({"error": "busy"})],
        _ => vec![json!({"t": "code", "code": "042917", "node": "aaaaaaaaaaaaaaaaaaaaaaaaaa"})],
    });
    let (dir, seen) = scripted_pen(script);
    let joins = Arc::new(CodeJoins::default());
    assert!(matches!(
        joins
            .start(
                dir.path(),
                named("studio.tail1234.ts.net:47021"),
                None,
                None
            )
            .await,
        Err(CodeJoinError::Unavailable(_))
    ));
    assert_eq!(seen.lock().unwrap().len(), 1);
    let script: Script = Arc::new(|v, _| match v["op"].as_str() {
        Some("status") => vec![json!({"features": ["join.code.magicdns/1"]})],
        _ => vec![json!({"error": "address must be an IP address and port"})],
    });
    let (dir, _seen) = scripted_pen(script);
    let joins = Arc::new(CodeJoins::default());
    assert!(matches!(
        joins.start(dir.path(), named("studio.tail1234.ts.net:47021"), None, None).await,
        Err(CodeJoinError::Invalid(t)) if t.starts_with("address must be")
    ));
    // An IP target never asks for status.
    let script: Script = Arc::new(|_, _| {
        vec![json!({"t": "code", "code": "042917", "node": "aaaaaaaaaaaaaaaaaaaaaaaaaa"})]
    });
    let (dir, seen) = scripted_pen(script);
    let joins = Arc::new(CodeJoins::default());
    joins
        .start(dir.path(), at("100.64.0.20"), None, None)
        .await
        .unwrap();
    assert_eq!(seen.lock().unwrap()[0]["op"], "join.code");
}
