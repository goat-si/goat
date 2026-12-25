// foldDescendants (launch_pages/3) and archivedPages (archived_pages/1) on one subscription: who sends a card that both
// have a say in, and when the counts of what an archived thread owns go out.
use super::*;

fn both() -> Value {
    let mut request = opted_in_fleet();
    request["projectPage"]["foldDescendants"] = json!(true);
    request
}

/// Five finished subagents of the archived `main`, three of `live`, and the archived side chat of `main`.
fn seed(host: &Fake) {
    create(host, "live", |_| {});
    create(host, "main", |_| {});
    create(host, "side", |t| t.side_chat_of = Some("main".into()));
    for (owner, count) in [("main", 5), ("live", 3)] {
        for i in 0..count {
            create(host, &format!("{owner}-sub-{i}"), |t| {
                t.parent = Some(goat2_contracts::ParentRef::new(owner.into(), "item".into()));
            });
        }
    }
    set_archived(host, "main", Some(ARCHIVED));
    set_archived(host, "side", Some(ARCHIVED));
}

/// The same threads on a linked machine.
fn peer_seed(host: &Fake) -> Vec<ThreadCard> {
    seed(host);
    let cards = host
        .store
        .cards()
        .into_iter()
        .filter(|card| card.id.0 != "t")
        .collect::<Vec<_>>();
    for card in &cards {
        host.store.delete(&card.id).unwrap();
    }
    cards
}

fn shown(frames: &[(Value, usize)]) -> HashSet<String> {
    ids(frames).into_iter().collect()
}

/// Threads still held under `owner`, by the newest page about them.
fn left(frames: &[(Value, usize)], owner: &str) -> Option<u64> {
    frames
        .iter()
        .rev()
        .filter(|(f, _)| f["type"] == "card_page")
        .flat_map(|(f, _)| f["pages"].as_array().unwrap())
        .find(|p| p["parentThreadId"] == owner && p["subagents"] == true)
        .map(|p| p["remaining"].as_u64().unwrap())
}

/// The live frames up to the next page update.
async fn update(ws: &mut Socket) -> Vec<(Value, usize)> {
    let frames = until_type(ws, "card_page").await;
    let last = &frames.last().unwrap().0;
    assert_eq!(
        (&last["update"], &last["subId"]),
        (&json!(true), &json!("live"))
    );
    frames
}

const FAMILY: &[&str] = &["main", "side"];

#[tokio::test]
async fn the_first_answer_leaves_out_archived_threads_and_finished_subagents_together() {
    let (_dir, host, url) = push_host().await;
    seed(&host);
    seed_archived(&host, "old", 20);
    let mut one_of_them = connect(&url).await;
    let mut only = opted_in_fleet();
    only["projectPage"]["archivedPages"] = json!(false);
    only["projectPage"]["foldDescendants"] = json!(true);
    let folded = subscribe(&mut one_of_them, None, only).await;
    assert!(shown(&folded).contains("main") && shown(&folded).contains("old-0000"));
    assert_eq!(left(&folded, "main"), Some(5));

    let mut ws = connect(&url).await;
    let first = subscribe(&mut ws, None, both()).await;
    assert_eq!(shown(&first), set_of(&["t", "live"]));
    assert_eq!(archived_pages(&first)[0]["remaining"], 21);
    assert_eq!(left(&first, "live"), Some(3));
    assert_eq!(
        left(&first, "main"),
        None,
        "a count for a thread the client was not sent"
    );
    silent(&mut ws, QUIET).await;

    // The page brings the thread, then the live feed brings the count of what it owns, once.
    let page = one_shot(&mut ws, "a", json!({"kind":"archived","query":"main"})).await;
    assert_eq!(shown(&page), set_of(FAMILY));
    assert_eq!(left(&update(&mut ws).await, "main"), Some(5));
    silent(&mut ws, QUIET).await;
    let read = one_shot(
        &mut ws,
        "s",
        json!({"kind":"children","parentThreadId":"main","before":null,"subagents":true}),
    )
    .await;
    assert_eq!(shown(&read).len(), 5);
    assert_eq!(left(&read, "main"), Some(0));
}

#[tokio::test]
async fn unarchiving_brings_the_count_of_held_subagents_with_the_thread() {
    let (_dir, host, url) = push_host().await;
    seed(&host);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, both()).await;
    broadcast(&host, rename(&host, "main", "renamed"));
    silent(&mut ws, QUIET).await;
    broadcast(&host, set_archived(&host, "main", None));
    let frames = update(&mut ws).await;
    assert_eq!(shown(&frames), set_of(FAMILY));
    assert_eq!(left(&frames, "main"), Some(5));
    // Archived again, the client keeps its card and the count stays.
    broadcast(&host, set_archived(&host, "main", Some(ARCHIVED)));
    assert_eq!(read(&mut ws).await["card"]["archivedAt"], ARCHIVED);
    silent(&mut ws, QUIET).await;
}

/// A held subagent that starts to matter goes out with its owners all the way up, also when the top one is archived and
/// left out: only the subagent between them names it.
#[tokio::test]
async fn a_subagent_that_wakes_brings_its_archived_owner() {
    let (_dir, host, url) = push_host().await;
    seed(&host);
    create(&host, "deep", |t| {
        t.parent = Some(goat2_contracts::ParentRef::new(
            "main-sub-1".into(),
            "item".into(),
        ))
    });
    let mut ws = connect(&url).await;
    let first = subscribe(&mut ws, None, both()).await;
    assert_eq!(shown(&first), set_of(&["t", "live"]));
    let pin = ThreadChanged {
        pinned_at: Some(Some(ARCHIVED.into())),
        ..Default::default()
    };
    broadcast(&host, change(&host, "deep", pin));
    let frames = update(&mut ws).await;
    assert_eq!(
        shown(&frames),
        set_of(&["main", "side", "main-sub-1", "deep"])
    );
    assert_eq!(left(&frames, "main"), Some(4));
    broadcast(&host, rename(&host, "main", "live from here on"));
    assert_eq!(read(&mut ws).await["card"]["title"], "live from here on");
}

#[tokio::test]
async fn a_gap_keeps_both_rules() {
    let (_dir, host, url) = push_host().await;
    seed(&host);
    seed_archived(&host, "old", 3);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, both()).await;
    rename(&host, "old-0000", "changed in the gap");
    rename(&host, "live-sub-0", "changed in the gap");
    set_archived(&host, "main", None);
    host.cards
        .send(CardUpdate::Reset(ResetReason::TooFarBehind))
        .unwrap();
    let mut frames = until_type(&mut ws, "cards_caught_up").await;
    if left(&frames, "main").is_none() {
        frames.extend(update(&mut ws).await);
    }
    assert_eq!(shown(&frames), set_of(FAMILY));
    assert_eq!(left(&frames, "main"), Some(5));
    // A full reset starts both over: nothing archived, and no count for what is archived again.
    set_archived(&host, "main", Some(ARCHIVED));
    host.store.delete(&"old-0001".into()).unwrap();
    host.cards
        .send(CardUpdate::Reset(ResetReason::ThreadMissing))
        .unwrap();
    let mut frames = until_type(&mut ws, "cards_caught_up").await;
    // The pages sent again after the first gap come before the reset, which drops them.
    let reset = frames
        .iter()
        .position(|(f, _)| f["type"] == "cards_reset")
        .unwrap();
    let frames = frames.split_off(reset);
    assert_eq!(shown(&frames), set_of(&["t", "live"]));
    assert_eq!(archived_pages(&frames)[0]["remaining"], 3);
    assert_eq!(
        (left(&frames, "main"), left(&frames, "live")),
        (None, Some(3))
    );
}

/// A linked machine follows both rules, whether it was there at connect or syncs later.
#[tokio::test]
async fn a_linked_machine_is_folded_and_its_archive_left_out() {
    for late in [false, true] {
        let (_dir, host, url) = push_host().await;
        let mut far = peer_seed(&host);
        let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
        *host.remote.lock().unwrap() = Some(hub.clone());
        let mut ws = connect(&url).await;
        if late {
            subscribe(&mut ws, None, both()).await;
        }
        let mut feed = hub.attach(machine("remote")).unwrap();
        sync(&mut feed, &far);
        let first = if late {
            let mut frames = until_type(&mut ws, "cards_caught_up").await;
            while !shown(&frames).contains("live") {
                frames.extend(until_type(&mut ws, "cards_caught_up").await);
            }
            frames
        } else {
            subscribe(&mut ws, None, both()).await
        };
        assert!(
            shown(&first).is_subset(&set_of(&["t", "live"])),
            "late {late}: {:?}",
            shown(&first)
        );
        let count = archived_pages(&first);
        assert_eq!(
            (&count[0]["nodeId"], &count[0]["remaining"]),
            (&json!("remote"), &json!(1)),
            "late {late}"
        );
        assert_eq!(
            (left(&first, "main"), left(&first, "live")),
            (None, Some(3)),
            "late {late}"
        );

        let mut seq = far.iter().map(|card| card.card_seq).max().unwrap() + 100;
        let mut change = |id: &str, edit: &dyn Fn(&mut ThreadCard)| {
            let card = far.iter_mut().find(|card| card.id.0 == id).unwrap();
            seq += 1;
            card.card_seq = seq;
            edit(card);
            let card = card.clone();
            feed.apply(|p| (p.changed(card), ()));
        };
        change("main", &|card| card.title = "renamed".into());
        silent(&mut ws, QUIET).await;
        change("main-sub-1", &|card| card.pinned_at = Some(ARCHIVED.into()));
        let frames = update(&mut ws).await;
        assert_eq!(
            shown(&frames),
            set_of(&["main", "side", "main-sub-1"]),
            "late {late}"
        );
        assert_eq!(left(&frames, "main"), Some(4), "late {late}");
        change("main", &|card| card.archived_at = None);
        assert!(read(&mut ws).await["card"]["archivedAt"].is_null());
    }
}
