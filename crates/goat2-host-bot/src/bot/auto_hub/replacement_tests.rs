use super::super::tests::{full_mesh_voters_default, lead_from_second};
use super::super::voters::tests::set_fleet_online;
use super::*;
use Phase::{Completed, EnrollingHub, ReplicatingCopy, SwitchingHub};
use Step::{Report, Switch};
use serde_json::json;

const CLUSTER: &str = "00367b68-60ef-4499-831b-c9af71b92617";

fn hub(owner: &str, members: &[&str], change: Value) -> HubState {
    let reservations: BTreeMap<_, _> = members.iter().zip(1_u64..).collect();
    let mut hub = json!({
        "v": 1, "generation": 3, "rosterRevision": 1, "owner": owner,
        "roster": {"laptop-a/goat": "goat"}, "tombstones": {}, "main": "laptop-a/goat",
        "reservations": reservations, "revision": 4, "dirty": null, "clean": null,
        "transfer": null, "grant": null, "assignment": "a".repeat(64), "pinned": false,
        "publication": null, "cancelled": [],
    });
    for (key, value) in change.as_object().unwrap() {
        hub[key] = value.clone();
    }
    serde_json::from_value(hub).unwrap()
}

fn moving_to(target: &str) -> Value {
    json!({"generation": 3, "rosterRevision": 1, "operation": "move", "source": "laptop-a",
        "target": target, "pin": true})
}

fn dirty() -> Value {
    json!({"generation": 3, "previousRevision": 3, "rosterRevision": 1, "operation": "write",
        "fence": 1, "replicas": ["laptop-c"]})
}

fn request(replacing: Option<&str>, expected: Option<&str>) -> DeviceReplacementIntent {
    let dir = tempfile::tempdir().unwrap();
    let asked = intent::Request {
        target_node_id: "laptop-c".into(),
        prefer_make_hub: true,
        replacing_node_id: replacing.map(str::to_owned),
        expected_previous_hub_node_id: expected.map(str::to_owned),
    };
    intent::arm(dir.path(), asked, intent::now_ms()).unwrap()
}

const READY: Seen = Seen {
    me: "laptop-c",
    enrolled: true,
    reachable: true,
    switchable: true,
};

#[test]
fn only_the_expected_hub_is_asked_to_move() {
    let all = ["laptop-a", "laptop-c", "studio-b"];
    let on_a = hub("laptop-a", &all, json!({}));
    let on_b = hub("studio-b", &all, json!({}));
    // Replacing laptop A leaves the Hub of an unrelated always-on computer alone, also when the
    // request does not say where the Hub was.
    let blocked = Report(EnrollingHub, Some(OTHER_HUB));
    for expected in [None, Some("laptop-a")] {
        let replace_a = request(Some("laptop-a"), expected);
        assert_eq!(next(&replace_a, &on_a, &READY), Switch);
        assert_eq!(next(&replace_a, &on_b, &READY), blocked);
    }
    let named = request(Some("laptop-a"), Some("studio-b"));
    assert_eq!(next(&named, &on_b, &READY), Switch);
    assert_eq!(next(&named, &on_a, &READY), blocked);
    let open = request(None, None);
    assert_eq!(next(&open, &on_b, &READY), Switch);
}

#[test]
fn the_move_waits_for_enrollment_and_an_online_hub() {
    let asked = request(Some("laptop-a"), None);
    let on_a = hub("laptop-a", &["laptop-a", "laptop-c"], json!({}));
    for (seen, why) in [
        (
            Seen {
                enrolled: false,
                ..READY
            },
            None,
        ),
        (
            Seen {
                switchable: false,
                ..READY
            },
            None,
        ),
        (
            Seen {
                reachable: false,
                switchable: false,
                ..READY
            },
            Some(AWAY),
        ),
    ] {
        assert_eq!(next(&asked, &on_a, &seen), Report(EnrollingHub, why));
    }
}

#[test]
fn an_accepted_move_is_followed_and_never_asked_for_twice() {
    let asked = request(Some("laptop-a"), None);
    let members = ["laptop-a", "laptop-c", "studio-b"];
    let to_me = moving_to("laptop-c");
    let copying = hub(
        "laptop-a",
        &members,
        json!({"transfer": to_me, "dirty": dirty()}),
    );
    let copied = hub("laptop-a", &members, json!({"transfer": to_me}));
    assert_eq!(
        next(&asked, &copying, &READY),
        Report(ReplicatingCopy, None)
    );
    assert_eq!(next(&asked, &copied, &READY), Report(SwitchingHub, None));
    let away = Seen {
        reachable: false,
        ..READY
    };
    assert_eq!(
        next(&asked, &copying, &away),
        Report(ReplicatingCopy, Some(AWAY))
    );
    assert_eq!(
        next(&asked, &copied, &away),
        Report(SwitchingHub, Some(AWAY))
    );
    let elsewhere = hub(
        "laptop-a",
        &members,
        json!({"transfer": moving_to("studio-b")}),
    );
    assert_eq!(
        next(&asked, &elsewhere, &READY),
        Report(EnrollingHub, Some(OTHER_MOVE))
    );
}

#[test]
fn completion_needs_an_installed_hub_that_cannot_bounce_back() {
    let asked = request(Some("laptop-a"), None);
    let both = ["laptop-a", "laptop-c"];
    let publication = |installed: bool| {
        json!({"pinned": true, "publication":
            {"operation": "move", "digest": "b".repeat(64), "installed": installed}})
    };
    let step = |hub: &HubState| next(&asked, hub, &READY);
    assert_eq!(
        step(&hub("laptop-c", &both, publication(true))),
        Report(Completed, None)
    );
    assert_eq!(
        step(&hub("laptop-c", &both, publication(false))),
        Report(SwitchingHub, None)
    );
    // A new computer starts as the only member of its own record. That is not the shared Hub.
    let solo = hub("laptop-c", &["laptop-c"], json!({"assignment": null}));
    assert_eq!(step(&solo), Report(EnrollingHub, None));
    // Chosen as the first shared Hub, but laptop A has not joined and could still bring its own.
    let chosen = hub("laptop-c", &["laptop-c", "studio-b"], json!({}));
    assert_eq!(step(&chosen), Report(EnrollingHub, None));
    assert_eq!(
        step(&hub("laptop-c", &both, json!({}))),
        Report(Completed, None)
    );
}

#[test]
fn a_replacement_that_leaves_the_hub_alone_ends_with_enrollment() {
    let asked = DeviceReplacementIntent {
        prefer_make_hub: false,
        ..request(Some("laptop-a"), None)
    };
    let on_b = hub("studio-b", &["laptop-a", "laptop-c", "studio-b"], json!({}));
    assert_eq!(next(&asked, &on_b, &READY), Report(Completed, None));
    let outside = Seen {
        enrolled: false,
        ..READY
    };
    assert_eq!(next(&asked, &on_b, &outside), Report(EnrollingHub, None));
}

fn arm(host: &Host, expected: &str, now_ms: u64) -> DeviceReplacementIntent {
    let asked = intent::Request {
        target_node_id: "second".into(),
        prefer_make_hub: true,
        replacing_node_id: Some("first".into()),
        expected_previous_hub_node_id: Some(expected.into()),
    };
    intent::arm(&host.options().data_dir, asked, now_ms).unwrap()
}

fn saved(host: &Host) -> (Phase, Option<String>) {
    let request = intent::load(&host.options().data_dir).unwrap().unwrap();
    (request.phase, request.last_error)
}

/// Three voters with standby copies off. The first owns the Hub, the second leads the record, so the
/// new computer coordinates its own move.
pub(crate) async fn moves_the_hub_it_coordinates(hosts: &BTreeMap<String, Host>) {
    let (locks, _peers) = full_mesh_voters_default(hosts).await;
    let (old, new) = (&hosts["first"], &hosts["second"]);
    lead_from_second(hosts).await;
    set_fleet_online(new, &["first", "second", "third"], "first");
    drop(locks);
    assert!(!old.settings_store().get().hub_standby_replication);

    // Nothing moves for another Hub, a request that ran out or one that was withdrawn.
    arm(new, "third", intent::now_ms());
    drive(new).await.unwrap();
    assert_eq!(saved(new), (EnrollingHub, Some(OTHER_HUB.into())));
    arm(new, "first", intent::now_ms() - intent::TTL_MS);
    drive(new).await.unwrap();
    assert_eq!(saved(new), (Phase::Failed, Some(intent::EXPIRED.into())));
    arm(new, "first", intent::now_ms());
    intent::cancel(&new.options().data_dir).unwrap();
    // The coordinator may have read the request before it was withdrawn, so count from here.
    let hub = state(new).await.unwrap();
    if hub.transfer.is_none() {
        drive(new).await.unwrap();
        assert_eq!(state(new).await.unwrap().transfer, None);
        assert_eq!(saved(new).0, Phase::Cancelled);
    }

    arm(new, "first", intent::now_ms());
    let mut last = None;
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            drive(new).await.unwrap();
            last = saved(new).1.or(last.take());
            let hub = state(new).await.unwrap();
            let moving = hub
                .transfer
                .as_ref()
                .is_some_and(|t| t.target == "second" && t.pin);
            let copied = hub
                .clean
                .as_ref()
                .is_some_and(|c| c.receipts.iter().any(|receipt| receipt.replica == "second"));
            if moving && copied {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no copy on demand for the requested move: {last:?}"));
    drive(new).await.unwrap();
    assert_eq!(saved(new), (SwitchingHub, None));
    assert_eq!(state(new).await.unwrap().owner, "first");

    // The old computer drops out before the move commits: the request pauses and nothing changes.
    let before = state(new).await.unwrap();
    set_fleet_online(new, &["second", "third"], "first");
    drive(new).await.unwrap();
    assert_eq!(saved(new), (SwitchingHub, Some(AWAY.into())));
    let after = state(new).await.unwrap();
    assert_eq!(
        (after.owner, after.generation, after.transfer),
        (before.owner, before.generation, before.transfer)
    );
}
