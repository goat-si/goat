use super::*;
use goat2_host_peer::pen::pen_node;

/// While the member list is stale only a member's new stream is refused; phones and pairings stay admitted.
#[test]
fn a_stale_member_list_refuses_new_member_streams_only() {
    use goat2_mesh::pen::{ServiceCaller, ServiceClient, ServicePairing};
    let member = ServiceFrom::Member(ServiceCaller {
        node_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        sign_pub: "s".into(),
        noise_pub: "n".into(),
        name: "A".into(),
    });
    let phone = ServiceFrom::Client(ServiceClient {
        id: "p".into(),
        noise_pub: "n".into(),
        account_verified: false,
    });
    let pairing = ServiceFrom::Pairing(ServicePairing {
        invite: "i".into(),
        noise_pub: "n".into(),
        sas: "123456".into(),
    });
    assert!(refused_while_stale(true, &member));
    assert!(!refused_while_stale(false, &member));
    assert!(!refused_while_stale(true, &phone));
    assert!(!refused_while_stale(true, &pairing));
}

/// A snapshot whose node (this one alone) has these relays, (url, uplink) each.
fn relays_snapshot(relays: &[(&str, &str)]) -> Snapshot {
    let me = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let relays: Vec<serde_json::Value> = relays
        .iter()
        .map(|(url, uplink)| serde_json::json!({"url": url, "uplink": uplink}))
        .collect();
    let line = serde_json::json!({"t": "snapshot", "gen": 1, "mesh": "mmmmmmmmmmmmmmmmmmmmmmmmmm", "self": me,
        "members": [{"nodeId": me, "noisePub": "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY", "name": "Me", "online": true}],
        "revoked": [], "relays": relays});
    goat2_mesh::pen::parse_snapshot(&line.to_string()).unwrap()
}

/// The phone invite's node info names the relays with an uplink first, in the node's order within each group, so a
/// pairing invite (which names two) never offers a relay this node is not connected to before one it is.
#[test]
fn the_invite_node_info_names_relays_with_an_uplink_first() {
    let data = tempfile::tempdir().unwrap();
    let info = node_info(
        &pen_node(data.path()),
        &relays_snapshot(&[
            ("https://a.example", "connecting"),
            ("https://b.example", "up"),
            ("https://c.example", "replaced"),
            ("https://d.example", "up"),
        ]),
    )
    .unwrap();
    assert_eq!(
        info.relays,
        vec![
            "https://b.example",
            "https://d.example",
            "https://a.example",
            "https://c.example"
        ]
    );
}

/// A relay is lost when it had an uplink and no longer has one (connecting, replaced or gone from the list).
#[test]
fn a_relay_that_loses_its_uplink_is_lost_once() {
    let before = relays_snapshot(&[
        ("https://a.example", "up"),
        ("https://b.example", "up"),
        ("https://c.example", "connecting"),
    ]);
    let after = relays_snapshot(&[
        ("https://a.example", "connecting"),
        ("https://b.example", "up"),
        ("https://c.example", "up"),
    ]);
    assert_eq!(lost_relays(&before, &after), vec!["https://a.example"]);
    assert!(
        lost_relays(&after, &after).is_empty(),
        "still down is not lost again"
    );
    let gone = relays_snapshot(&[("https://b.example", "up")]);
    assert_eq!(lost_relays(&after, &gone), vec!["https://c.example"]);
}

#[test]
fn node_info_ranked_demotes_circuit_open_primary_behind_healthy_fallback() {
    use goat2_mesh::relay_health::RelaySelector;
    let data = tempfile::tempdir().unwrap();
    let mut selector = RelaySelector::default();
    selector.record_success("https://a.example", 25.0, 1_000);
    selector.record_success("https://b.example", 40.0, 1_000);
    for i in 0..3 {
        selector.record_failure("https://a.example", 2_000 + i * 100);
    }
    let snap = relays_snapshot(&[("https://a.example", "up"), ("https://b.example", "up")]);
    let info = node_info_ranked(&pen_node(data.path()), &snap, &selector, 2_500).unwrap();
    assert_eq!(info.relays, vec!["https://b.example", "https://a.example"]);
}
