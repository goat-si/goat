//! P15-6: a thread group across three machines. The machine that spawns the batch (peer-a) keeps the group; its
//! members run on peer-a, peer-b and peer-c over the real Pen 2 peer RPC stack; the other machines keep no group.
//! A batch whose tasks all fail leaves no group behind, and the local child force-stops with an audit line.

use super::*;
use goat2_host_store::thread_groups::ThreadGroupStore;
use serde_json::json;

fn link(
    host: &Host,
    me: &str,
    peers: &[(
        &str,
        &tokio::sync::mpsc::Sender<(goat2_host::ws::peer::PeerIo, goat2_host::ws::peer::Peer)>,
    )],
) {
    let dialer = LoopbackMeshDialer::new(me, me);
    for (name, streams) in peers {
        dialer.register(name, name, (*streams).clone());
    }
    host.set_peer_dialer(dialer);
}

async fn call(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    unwrap_ok(
        host.mcp()
            .dispatch_extra(caller, path, args)
            .await
            .expect("a thread group path"),
    )
}

fn groups_on(host: &Host) -> usize {
    ThreadGroupStore::shared(&host.options().data_dir)
        .unwrap()
        .list(&Default::default())
        .len()
}

#[tokio::test]
async fn a_spawn_groups_children_on_three_machines_and_a_failed_batch_leaves_no_group() {
    let members = ["peer-a", "peer-b", "peer-c"];
    let peer_a = make_peer("peer-a", &members, manual_script()).await;
    let peer_b = make_peer("peer-b", &members, manual_script()).await;
    let peer_c = make_peer("peer-c", &members, instant_script()).await;
    link(
        &peer_a.host,
        "peer-a",
        &[("peer-b", &peer_b.streams), ("peer-c", &peer_c.streams)],
    );
    link(
        &peer_b.host,
        "peer-b",
        &[("peer-a", &peer_a.streams), ("peer-c", &peer_c.streams)],
    );
    link(
        &peer_c.host,
        "peer-c",
        &[("peer-a", &peer_a.streams), ("peer-b", &peer_b.streams)],
    );
    let (coordinator, caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "group-coord",
        "Release coordinator",
        RuntimeMode::FullAccess,
    )
    .await;

    let spawned = call(
        &peer_a.host,
        &caller,
        "thread_group.spawn",
        json!({
            "title": "Release 2.4",
            "tasks": [
                {"task": "Run the Linux suite", "title": "Linux", "cwd": "/tmp"},
                {"task": "Build on B", "title": "On B", "cwd": "/tmp", "target": {"host": "peer-b"}},
                {"task": "Build on C", "title": "On C", "cwd": "/tmp", "target": {"host": "peer-c"}}
            ],
            "clientRequestId": "release-fanout"
        }),
    )
    .await;
    assert_eq!(spawned["failed"], json!([]), "{spawned}");
    assert_eq!(spawned["rolledBack"], false);
    let group = &spawned["group"];
    assert_eq!(group["ownerMachine"], "peer-a");
    assert_eq!(group["createdBy"], coordinator.as_str());
    let members: Vec<(String, String, String)> = group["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["machineId"].as_str().unwrap().to_owned(),
                m["threadId"].as_str().unwrap().to_owned(),
                m["role"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let machines: BTreeSet<&str> = members.iter().map(|(m, _, _)| m.as_str()).collect();
    assert_eq!(
        machines,
        BTreeSet::from(["peer-a", "peer-b", "peer-c"]),
        "{members:?}"
    );
    assert_eq!(
        members[0],
        ("peer-a".into(), coordinator.to_string(), "parent".into())
    );
    assert_eq!(
        members
            .iter()
            .filter(|(_, _, role)| role == "child")
            .count(),
        3
    );
    for (machine, thread, role) in &members[1..] {
        assert_eq!(role, "child");
        let owner = match machine.as_str() {
            "peer-a" => &peer_a.host,
            "peer-b" => &peer_b.host,
            _ => &peer_c.host,
        };
        assert!(
            owner
                .store()
                .card(&ThreadId::new(thread.as_str()))
                .is_some(),
            "{thread} runs on {machine}"
        );
    }
    // The owner keeps the group; the other machines keep none (no replication, no consensus).
    assert_eq!(groups_on(&peer_a.host), 1);
    assert_eq!(groups_on(&peer_b.host), 0);
    assert_eq!(groups_on(&peer_c.host), 0);
    let listed = call(
        &peer_a.host,
        &caller,
        "thread_group.list",
        json!({"threadId": members[2].1}),
    )
    .await;
    assert_eq!(listed["groups"][0]["groupId"], group["groupId"]);

    // A batch where nothing starts (both machines unreachable) is rolled back: no orphan group.
    let failed = call(
        &peer_a.host,
        &caller,
        "thread_group.spawn",
        json!({
            "tasks": [
                {"task": "x", "target": {"host": "peer-gone"}},
                {"task": "y", "target": {"host": "peer-also-gone"}}
            ],
            "clientRequestId": "doomed-fanout"
        }),
    )
    .await;
    assert_eq!(failed["rolledBack"], true, "{failed}");
    assert_eq!(failed["failed"].as_array().unwrap().len(), 2);
    assert_eq!(groups_on(&peer_a.host), 1, "zero orphan groups");

    // The local child force-stops; its machine writes the audit line.
    let local_child = members
        .iter()
        .find(|(m, _, role)| m == "peer-a" && role == "child")
        .map(|(_, t, _)| t.clone())
        .unwrap();
    let stopped = call(
        &peer_a.host,
        &caller,
        "thread.force_stop",
        json!({"threadId": local_child, "reason": "release cancelled", "clientRequestId": "fs-local"}),
    )
    .await;
    assert!(
        matches!(
            stopped["status"].as_str(),
            Some("stopped" | "already_stopped")
        ),
        "{stopped}"
    );
    let audit = ThreadGroupStore::shared(&peer_a.host.options().data_dir)
        .unwrap()
        .force_stop_audit(10);
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].by, coordinator.as_str());

    for peer in [peer_a, peer_b, peer_c] {
        peer.server.abort();
        peer.host.shutdown().await;
    }
}
