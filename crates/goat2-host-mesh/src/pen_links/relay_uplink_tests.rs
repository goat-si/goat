use super::*;
use goat2_contracts::MeshHello;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const C: &str = "cccccccccccccccccccccccccc";
const T: &str = "2026-12-11T00:00:00Z";

struct NeverConnect;

impl PeerTransport for NeverConnect {
    fn open(&self, _target: ServiceTarget) -> TransportFuture {
        Box::pin(async { std::future::pending().await })
    }
}

fn hello(device: &str) -> PeerHello {
    PeerHello {
        hello: MeshHello {
            protocol_version: 1,
            min_protocol_version: 1,
            capabilities: vec!["cards".into()],
            host_version: "1".into(),
        },
        machine: serde_json::from_value(serde_json::json!({"nodeId": device, "name": "Peer"}))
            .unwrap(),
    }
}

fn member(node: &str) -> SnapshotMember {
    SnapshotMember {
        node_id: node.into(),
        noise_pub: "x".into(),
        name: "member".into(),
        online: true,
    }
}

/// Links node (bound to device) and records that its card link won path; returns its link generation.
fn linked(pen: &Arc<PenLinks>, node: &str, device: &str, path: PenPath) -> u64 {
    pen.set_machine_interest(1, None, device, MachineInterest::Focus)
        .unwrap();
    let link_gen = pen.members.lock().unwrap().get(node).unwrap().link_gen;
    let conn_gen = pen
        .on_link_connected(node, device, link_gen, hello(device))
        .expect("connects");
    pen.on_link_path(node, link_gen, conn_gen, &path);
    link_gen
}

// A card link that runs through a relay whose uplink went down is detached and attached again at once, so it dials a
// live path; links through another relay or direct keep running.
#[tokio::test]
async fn a_link_on_a_relay_that_lost_its_uplink_dials_again_and_others_stay() {
    let bindings = Arc::new(Bindings::in_memory());
    for (node, device) in [(A, "device-a"), (B, "device-b"), (C, "device-c")] {
        bindings.check_and_bind(device, node, T).unwrap();
    }
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnect),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A), member(B), member(C)]);
    let a = linked(
        &pen,
        A,
        "device-a",
        PenPath::Relay(Some("https://r1.example/".into())),
    );
    let b = linked(
        &pen,
        B,
        "device-b",
        PenPath::Relay(Some("https://r2.example".into())),
    );
    let c = linked(&pen, C, "device-c", PenPath::Direct(DirectClass::Lan));

    let retired = pen.retire_links_on_lost_relays(&["https://R1.example".into()]);

    assert_eq!(retired, vec![A.to_owned()]);
    {
        let held = pen.members.lock().unwrap();
        assert!(held[A].link_gen > a, "a new link for A");
        assert!(!held[A].connected);
        assert_eq!(held[B].link_gen, b);
        assert!(held[B].connected);
        assert_eq!(held[C].link_gen, c);
    }
    assert_eq!(pen.active_path_for_node(A), None);
    assert_eq!(pen.active_path_for_node(B), Some(MachinePath::Relay));
    assert_eq!(pen.active_path_for_node(C), Some(MachinePath::Direct));
    assert!(pen.links.has_link("device-a"), "attached again at once");
    assert!(
        pen.retire_links_on_lost_relays(&["https://r1.example".into()])
            .is_empty(),
        "nothing left on the lost relay"
    );
    pen.stop();
}
