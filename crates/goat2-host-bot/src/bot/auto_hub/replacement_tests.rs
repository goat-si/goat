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

/// The members of the record, seen from an enrolled laptop C while the Hub answers.
fn seen(members: &[&str]) -> Seen<'static> {
    Seen {
        me: "laptop-c",
        members: members.iter().map(|id| id.to_string()).collect(),
        reachable: true,
        switchable: true,
    }
}

const ALL: [&str; 3] = ["laptop-a", "laptop-c", "studio-b"];

#[test]
fn only_the_expected_hub_is_asked_to_move() {
    let on_a = hub("laptop-a", &ALL, json!({}));
    let on_b = hub("studio-b", &ALL, json!({}));
    let step = |request: &DeviceReplacementIntent, hub| next(request, hub, &seen(&ALL));
    // Replacing laptop A leaves the Hub of an unrelated always-on computer alone, also when the
    // request does not say where the Hub was.
    let blocked = Report(EnrollingHub, Some(OTHER_HUB));
    for expected in [None, Some("laptop-a")] {
        let replace_a = request(Some("laptop-a"), expected);
        assert_eq!(step(&replace_a, &on_a), Switch);
        assert_eq!(step(&replace_a, &on_b), blocked);
    }
    let named = request(Some("laptop-a"), Some("studio-b"));
    assert_eq!(step(&named, &on_b), Switch);
    assert_eq!(step(&named, &on_a), blocked);
    assert_eq!(step(&request(None, None), &on_b), Switch);
}

#[test]
fn the_move_waits_for_enrollment_and_an_online_hub() {
    let asked = request(Some("laptop-a"), None);
    let on_a = hub("laptop-a", &ALL, json!({}));
    let mut view = seen(&["laptop-a"]);
    assert_eq!(next(&asked, &on_a, &view), Report(EnrollingHub, None));
    view = seen(&ALL);
    view.switchable = false;
    assert_eq!(next(&asked, &on_a, &view), Report(EnrollingHub, None));
    view.reachable = false;
    assert_eq!(next(&asked, &on_a, &view), Report(EnrollingHub, Some(AWAY)));
}

#[test]
fn an_accepted_move_is_followed_and_never_asked_for_twice() {
    let asked = request(Some("laptop-a"), None);
    let to_me = moving_to("laptop-c");
    let copying = hub(
        "laptop-a",
        &ALL,
        json!({"transfer": to_me, "dirty": dirty()}),
    );
    let copied = hub("laptop-a", &ALL, json!({"transfer": to_me}));
    let mut view = seen(&ALL);
    assert_eq!(next(&asked, &copying, &view), Report(ReplicatingCopy, None));
    assert_eq!(next(&asked, &copied, &view), Report(SwitchingHub, None));
    let elsewhere = hub("laptop-a", &ALL, json!({"transfer": moving_to("studio-b")}));
    let other = Report(EnrollingHub, Some(OTHER_MOVE));
    assert_eq!(next(&asked, &elsewhere, &view), other);
    view.reachable = false;
    assert_eq!(
        next(&asked, &copying, &view),
        Report(ReplicatingCopy, Some(AWAY))
    );
    assert_eq!(
        next(&asked, &copied, &view),
        Report(SwitchingHub, Some(AWAY))
    );
}

#[test]
fn only_a_pinned_and_installed_move_completes() {
    let asked = request(Some("laptop-a"), None);
    let moved = |installed: bool, main: &str| {
        let change = json!({"pinned": true, "roster": {main: "goat"}, "main": main,
            "publication": {"operation": "move", "digest": "b".repeat(64), "installed": installed}});
        next(&asked, &hub("laptop-c", &ALL, change), &seen(&ALL))
    };
    assert_eq!(moved(false, "laptop-a/goat"), Report(SwitchingHub, None));
    assert_eq!(moved(true, "laptop-a/goat"), Report(Completed, None));
    // The Hub came here, but laptop A had joined it with its own bots left on its disk.
    assert_eq!(
        moved(true, "studio-b/goat"),
        Report(Completed, Some(LEFT_BEHIND))
    );
}

#[test]
fn owning_the_hub_without_a_move_is_not_a_replacement() {
    let asked = request(Some("laptop-a"), None);
    let step = |hub: &HubState, members| next(&asked, hub, &seen(members));
    let waiting = Report(EnrollingHub, None);
    // A new computer starts as the only member of its own record.
    let solo = hub("laptop-c", &["laptop-c"], json!({"assignment": null}));
    assert_eq!(step(&solo, &["laptop-c"]), waiting);
    // It holds the shared Hub. Laptop A has a reserved place at most, or hands its bots over now.
    let shared = hub(
        "laptop-c",
        &ALL,
        json!({"roster": {"laptop-c/goat": "goat"}}),
    );
    assert_eq!(step(&shared, &["laptop-c", "studio-b"]), waiting);
    let grant = json!({"grant": {"generation": 3, "operation": "join", "machine": "laptop-a",
        "source": {"n": 1, "id": CLUSTER}, "destination": {"n": 1, "id": CLUSTER}, "node": 7,
        "digest": "c".repeat(64)}});
    assert_eq!(step(&hub("laptop-c", &ALL, grant), &ALL), waiting);
    // Laptop A joined without its bots. They were not moved, and the person is told so.
    assert_eq!(step(&shared, &ALL), Report(Phase::Failed, Some(NOT_MOVED)));
}

#[test]
fn a_replacement_that_leaves_the_hub_alone_ends_with_enrollment() {
    let asked = DeviceReplacementIntent {
        prefer_make_hub: false,
        ..request(Some("laptop-a"), None)
    };
    let on_b = |main: &str| hub("studio-b", &ALL, json!({"roster": {main: "goat"}}));
    let merged = on_b("laptop-a/goat");
    assert_eq!(next(&asked, &merged, &seen(&ALL)), Report(Completed, None));
    assert_eq!(
        next(&asked, &on_b("studio-b/goat"), &seen(&ALL)),
        Report(Completed, Some(LEFT_BEHIND))
    );
    assert_eq!(
        next(&asked, &merged, &seen(&["laptop-a", "studio-b"])),
        Report(EnrollingHub, None)
    );
}

#[tokio::test(start_paused = true)]
async fn a_move_that_was_called_off_rests_before_the_next_try() {
    let attempts = Attempts::default();
    let pass = async |secs| tokio::time::advance(Duration::from_secs(secs)).await;
    assert_eq!(attempts.turn("one"), Turn::Ask);
    assert_eq!(attempts.turn("one"), Turn::Rest);
    pass(5).await;
    assert_eq!(
        attempts.turn("one"),
        Turn::Ask,
        "a busy Hub is asked again soon"
    );
    attempts.accepted("one");
    assert_eq!(attempts.turn("one"), Turn::CalledOff);
    pass(60).await;
    assert_eq!(attempts.turn("one"), Turn::Rest);
    pass(5).await;
    assert_eq!(attempts.turn("one"), Turn::Ask);
    pass(120).await;
    assert_eq!(attempts.turn("one"), Turn::Rest, "the rest grows");
    assert_eq!(
        attempts.turn("two"),
        Turn::Ask,
        "a new request starts afresh"
    );
    for _ in 0..40 {
        pass(301).await;
        assert_eq!(
            attempts.turn("two"),
            Turn::Ask,
            "never more than five minutes"
        );
    }
}

fn arm(dir: &std::path::Path, expected: &str, now_ms: u64) -> DeviceReplacementIntent {
    let asked = intent::Request {
        target_node_id: "second".into(),
        prefer_make_hub: true,
        replacing_node_id: Some("first".into()),
        expected_previous_hub_node_id: Some(expected.into()),
    };
    intent::arm(dir, asked, now_ms).unwrap()
}

fn shown(host: &Host) -> (Phase, Option<String>) {
    let request = saved(host).unwrap().unwrap();
    (request.phase, request.last_error)
}

/// Passes of this test and of the live coordinator until the request shows this.
async fn until(host: &Host, phase: Phase, error: Option<&str>) {
    let expected = (phase, error.map(str::to_owned));
    let mut trail = vec![shown(host)];
    let reached = tokio::time::timeout(Duration::from_secs(60), async {
        while trail.last() != Some(&expected) {
            drive(host).await.unwrap();
            tokio::task::yield_now().await;
            let now = shown(host);
            if trail.last() != Some(&now) {
                trail.push(now);
            }
        }
    });
    let reached = reached.await.is_ok();
    assert!(reached, "expected {expected:?}, saw {trail:?}");
}

/// Three voters with standby copies off. The first owns the Hub, the second leads the record, so the
/// new computer coordinates its own move.
pub(crate) async fn moves_the_hub_it_coordinates(hosts: &BTreeMap<String, Host>) {
    let (locks, _peers) = full_mesh_voters_default(hosts).await;
    let (old, new) = (&hosts["first"], &hosts["second"]);
    let dir = &new.options().data_dir;
    lead_from_second(hosts).await;
    let all = ["first", "second", "third"];
    set_fleet_online(new, &all, "first");
    drop(locks);
    assert!(!old.settings_store().get().hub_standby_replication);

    // Nothing moves for another Hub, for a request that ran out, or for one that was withdrawn.
    arm(dir, "third", intent::now_ms());
    until(new, EnrollingHub, Some(OTHER_HUB)).await;
    arm(dir, "first", intent::now_ms() - intent::TTL_MS);
    until(new, Phase::Failed, Some(intent::EXPIRED)).await;
    let elsewhere = tempfile::tempdir().unwrap();
    arm(elsewhere.path(), "first", intent::now_ms());
    intent::cancel(elsewhere.path()).unwrap();
    std::fs::copy(elsewhere.path().join(intent::FILE), dir.join(intent::FILE)).unwrap();
    drive(new).await.unwrap();
    assert_eq!(shown(new).0, Phase::Cancelled);
    let hub = state(new).await.unwrap();
    assert_eq!((hub.owner.as_str(), &hub.transfer), ("first", &None));

    // A move decided on another generation of the Hub is refused, also by the computer that coordinates it.
    let asked = SetHubRequest {
        node_id: "second".into(),
        confirm_switch: true,
        confirm_takeover: false,
    };
    let mut other = hub.clone();
    other.generation += 1;
    let refused = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let reason = switch_hub_from(new, asked.clone(), Some(other.clone())).await;
            // The coordinator's own pass can hold the lock at this moment.
            match reason.unwrap_err() {
                busy if busy == "Hub reconciliation in progress" => tokio::task::yield_now().await,
                reason => return reason,
            }
        }
    });
    assert_eq!(refused.await.unwrap(), "stale Hub selection");

    // The copy starts on demand and reaches this computer. The Hub waits for the old lease to end.
    arm(dir, "first", intent::now_ms());
    until(new, SwitchingHub, None).await;
    let moving = state(new).await.unwrap();
    let transfer = moving.transfer.clone().unwrap();
    assert!(transfer.pin && transfer.target == "second");
    let copies = moving.clean.as_ref().unwrap().receipts.iter();
    assert!(
        copies
            .into_iter()
            .any(|receipt| receipt.replica == "second")
    );

    // The old computer drops out before the move commits: the request pauses, nothing changes.
    set_fleet_online(new, &["second", "third"], "first");
    until(new, SwitchingHub, Some(AWAY)).await;
    let paused = state(new).await.unwrap();
    assert_eq!(
        (&paused.owner, paused.generation, &paused.transfer),
        (&moving.owner, moving.generation, &moving.transfer)
    );
    set_fleet_online(new, &all, "first");
    until(new, SwitchingHub, None).await;

    // The Hub calls the move off. The person sees why, and the bots get a rest before the next try.
    transfer::cancel(new, &transfer.operation).await.unwrap();
    until(new, EnrollingHub, Some(CALLED_OFF)).await;
    for _ in 0..3 {
        drive(new).await.unwrap();
    }
    let rested = state(new).await.unwrap();
    assert_eq!((rested.owner.as_str(), rested.transfer), ("first", None));
}
