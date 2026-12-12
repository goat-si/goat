use super::direct_hint::DirectPathHint;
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

// P15-9 (A-Gate R1): a direct candidate that commits between the relay-lost retire's first read of the links' paths and
// its lock keeps its promoted link: the retire picks its links again under the lock.
#[tokio::test]
async fn a_direct_commit_between_the_relay_read_and_the_lock_keeps_the_promoted_link() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnect),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    let link_gen = linked(
        &pen,
        A,
        "device-a",
        PenPath::Relay(Some("https://r1.example".into())),
    );
    let committed = Arc::new(Mutex::new(None));
    {
        let (pen2, committed) = (pen.clone(), committed.clone());
        *pen.retire_hook.lock().unwrap() = Some(Box::new(move || {
            *committed.lock().unwrap() = pen2.on_link_connected_on_path(
                A,
                "device-a",
                link_gen,
                hello("device-a"),
                Some(&PenPath::Direct(DirectClass::Lan)),
            );
        }));
    }

    let retired = pen.retire_links_on_lost_relays(&["https://r1.example".into()]);

    let conn_gen = committed
        .lock()
        .unwrap()
        .expect("the direct candidate committed");
    assert!(
        retired.is_empty(),
        "the promoted link was retired: {retired:?}"
    );
    {
        let held = pen.members.lock().unwrap();
        assert_eq!(held[A].link_gen, link_gen, "the same link");
        assert_eq!(held[A].conn_gen, conn_gen, "on the committed connection");
        assert!(held[A].connected);
    }
    assert_eq!(pen.active_path_for_node(A), Some(MachinePath::Direct));
    pen.stop();
}

// The other order: a retire that ran first moved the link on, so the candidate's commit (for the old link) fails and
// the link dials again.
#[tokio::test]
async fn a_commit_after_the_relay_lost_retire_belongs_to_the_old_link_and_fails() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnect),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    let link_gen = linked(
        &pen,
        A,
        "device-a",
        PenPath::Relay(Some("https://r1.example".into())),
    );
    assert_eq!(
        pen.retire_links_on_lost_relays(&["https://r1.example".into()]),
        vec![A.to_owned()]
    );
    assert_eq!(
        pen.on_link_connected_on_path(
            A,
            "device-a",
            link_gen,
            hello("device-a"),
            Some(&PenPath::Direct(DirectClass::Lan)),
        ),
        None
    );
    assert_eq!(pen.active_path_for_node(A), None);
    pen.stop();
}

// P15-9: the direct-path hint a relayed thread view follows mirrors the card link's recorded path; each move onto a
// direct path is a new epoch; a path line from an older connection changes nothing; a watcher created late starts
// from the current state.
#[tokio::test]
async fn the_direct_path_hint_follows_the_card_link_path() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnect),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    let mut early = pen.direct_path_hint(A);
    assert_eq!(*early.borrow_and_update(), DirectPathHint::default());

    pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus)
        .unwrap();
    let link_gen = pen.members.lock().unwrap().get(A).unwrap().link_gen;
    let relayed = pen
        .on_link_connected(A, "device-a", link_gen, hello("device-a"))
        .unwrap();
    pen.on_link_path(
        A,
        link_gen,
        relayed,
        &PenPath::Relay(Some("https://r1.example".into())),
    );
    assert!(!early.borrow_and_update().direct);

    // A committed direct candidate: connection and path in one step, a new epoch.
    let direct = pen
        .on_link_connected_on_path(
            A,
            "device-a",
            link_gen,
            hello("device-a"),
            Some(&PenPath::Direct(DirectClass::Lan)),
        )
        .unwrap();
    assert!(early.has_changed().unwrap());
    assert_eq!(
        *early.borrow_and_update(),
        DirectPathHint {
            epoch: 1,
            direct: true
        }
    );
    assert!(
        pen.direct_path_hint(A).borrow().direct,
        "a late watcher starts at direct"
    );

    // The relayed connection's late path line is not the current connection's.
    pen.on_link_path(
        A,
        link_gen,
        relayed,
        &PenPath::Relay(Some("https://r1.example".into())),
    );
    assert!(!early.has_changed().unwrap());

    // The link drops, then comes back direct: cleared, then a new epoch.
    pen.on_link_disconnected(A, link_gen, direct);
    assert!(!early.borrow_and_update().direct);
    let again = pen
        .on_link_connected(A, "device-a", link_gen, hello("device-a"))
        .unwrap();
    pen.on_link_path(A, link_gen, again, &PenPath::Direct(DirectClass::Tailscale));
    assert_eq!(
        *early.borrow_and_update(),
        DirectPathHint {
            epoch: 2,
            direct: true
        }
    );
    pen.stop();
}
