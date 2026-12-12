//! The batch drain contract: a burst of child-card updates costs one notification for their parent and none for
//! anyone else, and touches only the cards it names.

use goat2_client_core::indexes::encode_remote_machine_thread_id;
use goat2_client_core::{CardIndexes, ChildCard, IndexNotifications, IndexSizes, LaunchedBy};

fn card(id: &str) -> ChildCard {
    ChildCard {
        id: id.to_owned(),
        node_id: None,
        parent_thread_id: None,
        launched_by: None,
        title: id.to_owned(),
        status: "idle".to_owned(),
        active_run_id: None,
        active_run_started_at: None,
        latest_run_completed_at: None,
        latest_run_outcome: None,
        latest_answer_excerpt: String::new(),
        archived_at: None,
        fenced: false,
        needs_you_kind: None,
        open_asks: 0,
        provider_instance_id: "codex".to_owned(),
        model: "model".to_owned(),
    }
}

fn on(node: &str, mut card: ChildCard) -> ChildCard {
    card.node_id = Some(node.to_owned());
    card
}

fn child_of(parent: &str, id: &str) -> ChildCard {
    ChildCard {
        parent_thread_id: Some(parent.to_owned()),
        ..card(id)
    }
}

fn delegated(launcher: &str, environment_id: &str, mut card: ChildCard) -> ChildCard {
    card.launched_by = Some(LaunchedBy {
        thread_id: launcher.to_owned(),
        environment_id: Some(environment_id.to_owned()),
        via: Some("delegate_task".to_owned()),
        kind: Some("launch".to_owned()),
    });
    card
}

fn running(mut card: ChildCard, excerpt: &str) -> ChildCard {
    card.status = "running".to_owned();
    card.active_run_id = Some(format!("run-{}", card.id));
    card.latest_answer_excerpt = excerpt.to_owned();
    card
}

fn lists(keys: &[&str]) -> IndexNotifications {
    IndexNotifications {
        child_lists: keys.iter().map(|k| (*k).to_owned()).collect(),
        ..IndexNotifications::default()
    }
}

/// The coordinator's 12 children: 8 here, 4 delegated from another machine naming this host by node id.
fn coordinator_children(title: &str, excerpt: &str) -> Vec<ChildCard> {
    (0..12)
        .map(|i| {
            let id = format!("thr_kid_{i}");
            let mut kid = if i < 8 {
                child_of("thr_coord", &id)
            } else {
                delegated("thr_coord", "uuid-mbp", on("uuid-cc05", card(&id)))
            };
            kid.title = format!("kid {i} {title}");
            running(kid, excerpt)
        })
        .collect()
}

/// 600 unrelated cards: 20 parents with 25 children each, a remote lane with 78 delegated tasks, and the two parents.
fn unrelated() -> Vec<ChildCard> {
    let mut cards = vec![card("thr_coord"), on("uuid-lidge", card("thr_lane"))];
    for p in 0..20 {
        cards.push(card(&format!("thr_other_{p}")));
        for c in 0..25 {
            cards.push(running(
                child_of(&format!("thr_other_{p}"), &format!("thr_other_{p}_{c}")),
                "x",
            ));
        }
    }
    for c in 0..78 {
        cards.push(delegated(
            "thr_lane",
            "uuid-lidge",
            on("uuid-cc05", card(&format!("thr_lane_task_{c}"))),
        ));
    }
    assert_eq!(cards.len(), 600);
    cards
}

#[test]
fn twelve_child_updates_tell_their_parent_once_and_nobody_else() {
    let mut indexes = CardIndexes::new(Some("uuid-mbp"));
    indexes.record_cards(unrelated());
    indexes.record_cards(coordinator_children("round 0", ""));
    let lane = encode_remote_machine_thread_id("uuid-lidge", "thr_lane");
    assert_eq!(indexes.child_cards("thr_coord").len(), 12);
    assert_eq!(indexes.child_cards(&lane).len(), 78);
    let order: Vec<String> = indexes
        .child_cards("thr_coord")
        .into_iter()
        .map(|h| h.card.id)
        .collect();
    let other_before = indexes.child_cards("thr_other_0");
    let lane_before = indexes.child_cards(&lane);
    indexes.drain_notifications();

    for round in 1..=10 {
        let placed = indexes.placements();
        let told = indexes.record_cards(coordinator_children(&format!("round {round}"), ""));
        assert_eq!(told, lists(&["thr_coord"]), "round {round}");
        // Each update looks at its own card only: no unrelated card is placed again.
        assert_eq!(indexes.placements() - placed, 12, "round {round}");
        assert_eq!(
            indexes.drain_notifications(),
            lists(&["thr_coord"]),
            "round {round}"
        );
        let read = indexes.child_cards("thr_coord");
        assert_eq!(
            read.iter().map(|h| h.card.id.clone()).collect::<Vec<_>>(),
            order
        );
        assert_eq!(read[0].card.title, format!("kid 0 round {round}"));
    }

    // Excerpt-only ticks of running children are silent, but the list holds the newest cards.
    let told = indexes.record_cards(coordinator_children("round 10", "streaming"));
    assert_eq!(told, IndexNotifications::default());
    assert!(!indexes.has_pending_notifications());
    assert!(
        indexes
            .child_cards("thr_coord")
            .iter()
            .all(|h| h.card.latest_answer_excerpt == "streaming")
    );

    // Three bursts before one frame: one notification.
    for round in 11..14 {
        indexes.record_cards(coordinator_children(&format!("round {round}"), ""));
    }
    assert_eq!(indexes.drain_notifications(), lists(&["thr_coord"]));

    // An unrelated parent's child arriving and leaving tells that parent only, and touches 1 card each way.
    let placed = indexes.placements();
    assert_eq!(
        indexes.record_cards(vec![child_of("thr_other_1", "thr_new")]),
        lists(&["thr_other_1"])
    );
    assert_eq!(
        indexes.remove_card("thr_new", None),
        lists(&["thr_other_1"])
    );
    assert_eq!(indexes.placements() - placed, 1);
    // Each call tells, but the frame ends with the list it started with: the drain leaves it out.
    assert_eq!(indexes.drain_notifications(), IndexNotifications::default());
    // Arrived in one frame, left in the next: both frames report it.
    indexes.record_cards(vec![child_of("thr_other_1", "thr_new")]);
    assert_eq!(indexes.drain_notifications(), lists(&["thr_other_1"]));
    indexes.remove_card("thr_new", None);
    assert_eq!(indexes.drain_notifications(), lists(&["thr_other_1"]));
    assert_eq!(indexes.child_cards("thr_other_0"), other_before);
    assert_eq!(indexes.child_cards(&lane), lane_before);
}

#[test]
fn a_launcher_machine_move_tells_both_launchers() {
    let mut indexes = CardIndexes::new(Some("uuid-mbp"));
    indexes.record_cards(vec![card("thr_p"), on("uuid-lidge", card("thr_p"))]);
    let task = |env: &str| delegated("thr_p", env, on("uuid-cc05", card("thr_task")));
    let remote = encode_remote_machine_thread_id("uuid-lidge", "thr_p");
    assert_eq!(
        indexes.record_cards(vec![task("goat2-local")]),
        lists(&["thr_p"])
    );
    // The row view is the same; only the launcher machine moved.
    let told = indexes.record_cards(vec![task("uuid-lidge")]);
    let mut expected = vec![remote.as_str(), "thr_p"];
    expected.sort();
    assert_eq!(told, lists(&expected));
    assert!(indexes.child_cards("thr_p").is_empty());
    assert_eq!(
        indexes.child_cards("goat2-remote:uuid%2Dlidge:thr_p").len(),
        1
    );
}

#[test]
fn removal_and_clear_leave_no_index_entries() {
    let mut indexes = CardIndexes::new(Some("uuid-mbp"));
    let cards = vec![
        on("uuid-lidge", card("thr_lane")),
        delegated("thr_lane", "uuid-lidge", on("uuid-cc05", card("thr_task"))),
        child_of("thr_p", "thr_kid"),
        card("thr_p"),
    ];
    indexes.record_cards(cards.clone());
    for c in &cards {
        indexes.remove_card(&c.id, c.node_id.as_deref());
    }
    assert_eq!(indexes.inspect(), IndexSizes::default());

    indexes.record_cards(cards);
    indexes.drain_notifications();
    let lane = encode_remote_machine_thread_id("uuid-lidge", "thr_lane");
    let mut expected = vec![lane.as_str(), "thr_p"];
    expected.sort();
    assert_eq!(indexes.clear_cards(), lists(&expected));
    assert_eq!(indexes.clear_cards(), IndexNotifications::default());
    assert_eq!(
        indexes.record_cards(Vec::new()),
        IndexNotifications::default()
    );
    assert_eq!(indexes.inspect(), IndexSizes::default());
    assert_eq!(indexes.drain_notifications(), lists(&expected));
}
