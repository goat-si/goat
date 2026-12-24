// Archived threads on demand (archived_pages/1): what a subscription that opts in gets, and what it reads in pages.
use super::*;
use goat2_contracts::ProjectCardRequest;

const ARCHIVED: &str = "2026-12-20T00:00:00Z";

fn stamp(minute: usize) -> String {
    format!("2026-12-20T{:02}:{:02}:00Z", minute / 60, minute % 60)
}

/// The paged request of a client that supports archived paging.
fn opted_in() -> Value {
    let mut request = initial_request();
    request["projectPage"]["archivedPages"] = json!(true);
    request
}

fn opted_in_fleet() -> Value {
    let mut request = opted_in();
    request["projectPage"]["launchChildren"] = json!(true);
    request["projectPage"]["crossMachineLaunchChildren"] = json!(true);
    request
}

fn create(host: &Fake, id: &str, patch: impl FnOnce(&mut ThreadCreated)) {
    let mut thread = ThreadCreated {
        title: id.into(),
        project_id: Some("p".into()),
        ..created()
    };
    patch(&mut thread);
    host.store.create(&id.into(), thread).unwrap();
}

/// Writes the change and returns the store's card, as the host's relay would broadcast it.
fn change(host: &Fake, id: &str, change: ThreadChanged) -> ThreadCard {
    host.store
        .append(&id.into(), vec![LogEvent::ThreadChanged(Box::new(change))])
        .unwrap();
    host.store.card(&id.into()).unwrap()
}

fn set_archived(host: &Fake, id: &str, at: Option<&str>) -> ThreadCard {
    change(
        host,
        id,
        ThreadChanged {
            archived_at: Some(at.map(str::to_owned)),
            ..Default::default()
        },
    )
}

fn rename(host: &Fake, id: &str, title: &str) -> ThreadCard {
    change(
        host,
        id,
        ThreadChanged {
            title: Some(title.into()),
            ..Default::default()
        },
    )
}

fn broadcast(host: &Fake, card: ThreadCard) {
    host.cards
        .send(CardUpdate::Changed(Arc::new(card)))
        .unwrap();
}

fn seed_archived(host: &Fake, prefix: &str, count: usize) {
    for i in 0..count {
        let id = format!("{prefix}-{i:04}");
        create(host, &id, |_| {});
        set_archived(host, &id, Some(&stamp(i * 2)));
    }
}

/// `n` archived threads of another machine, archived in the odd minutes between the local ones.
fn peer_archived(n: usize) -> Vec<ThreadCard> {
    peer_roots(n)
        .into_iter()
        .enumerate()
        .map(|(i, mut card)| {
            card.id = format!("far-{i:04}").into();
            card.title = card.id.0.clone();
            card.archived_at = Some(stamp(i * 2 + 1));
            card
        })
        .collect()
}

fn attach(host: &Fake, cards: &[ThreadCard]) -> (Arc<RemoteCards>, Feed) {
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("remote")).unwrap();
    sync(&mut feed, cards);
    (hub, feed)
}

async fn one_shot(ws: &mut Socket, sub: &str, request: Value) -> Vec<(Value, usize)> {
    write(
        ws,
        json!({"type":"subscribe_cards","subId":sub,"includeRemote":true,"projectPage":request}),
    )
    .await;
    until_type(ws, "card_page").await
}

async fn refused(ws: &mut Socket, sub: &str, request: Value) -> bool {
    write(
        ws,
        json!({"type":"subscribe_cards","subId":sub,"includeRemote":true,"projectPage":request}),
    )
    .await;
    read(ws).await["code"] == "bad_frame"
}

fn archived_pages(frames: &[(Value, usize)]) -> Vec<Value> {
    metadata(frames)["pages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|page| page["archived"] == true)
        .cloned()
        .collect()
}

const QUIET: Duration = Duration::from_millis(300);

#[tokio::test]
async fn first_answer_leaves_archived_threads_out_and_counts_them() {
    let (_dir, host, url) = push_host().await;
    seed_project(&host, "p", 5);
    seed_archived(&host, "old", 60);
    let old = |frames: &[(Value, usize)]| {
        ids(frames)
            .iter()
            .filter(|id| id.starts_with("old-"))
            .count()
    };
    // Clients that do not opt in keep getting every archived card, paged or not, and no new field.
    let mut plain = connect(&url).await;
    let full = subscribe(
        &mut plain,
        None,
        json!({"type":"subscribe_cards","subId":"c"}),
    )
    .await;
    assert_eq!(old(&full), 60);
    let mut legacy = connect(&url).await;
    let paged = subscribe(&mut legacy, None, initial_request()).await;
    assert_eq!(old(&paged), 60);
    assert!(archived_pages(&paged).is_empty());

    let mut ws = connect(&url).await;
    let first = subscribe(&mut ws, None, opted_in()).await;
    eprintln!(
        "first answer (cards, JSON bytes): before {:?}, opted in {:?}",
        (ids(&paged).len(), bytes(&paged)),
        (ids(&first).len(), bytes(&first))
    );
    assert_eq!(old(&first), 0);
    assert_eq!(ids(&first).len(), 6);
    assert!(bytes(&first) < bytes(&paged) / 5);
    assert_eq!(
        archived_pages(&first),
        [json!({"projectId":null,"before":null,"totalCount":60,"remaining":60,"archived":true})]
    );
}

#[tokio::test]
async fn archived_pages_cover_local_and_remote_threads_once_newest_first() {
    for request in [opted_in(), opted_in_fleet()] {
        let (_dir, host, url) = push_host().await;
        seed_project(&host, "p", 3);
        seed_archived(&host, "old", 40);
        let mut far = peer_archived(35);
        far.extend(peer_roots(2).into_iter().map(|mut card| {
            card.card_seq += 100;
            card
        }));
        let (_hub, _feed) = attach(&host, &far);
        let mut ws = connect(&url).await;
        let first = subscribe(&mut ws, None, request).await;
        assert!(
            ids(&first)
                .iter()
                .all(|id| !id.starts_with("old-") && !id.starts_with("far-"))
        );
        let counts: Vec<_> = archived_pages(&first)
            .iter()
            .map(|page| (page["nodeId"].clone(), page["remaining"].clone()))
            .collect();
        assert_eq!(
            counts,
            [(json!(null), json!(40)), (json!("remote"), json!(35))]
        );

        let one = one_shot(&mut ws, "a1", json!({"kind":"archived"})).await;
        let page = one.last().unwrap().0["pages"][0].clone();
        assert_eq!(ids(&one).len(), 50);
        assert_eq!(page["archived"], true);
        assert_eq!(
            (&page["totalCount"], &page["remaining"]),
            (&json!(75), &json!(25))
        );
        let two = one_shot(
            &mut ws,
            "a2",
            json!({"kind":"archived","before":page["before"]}),
        )
        .await;
        let last = &two.last().unwrap().0["pages"][0];
        assert_eq!(
            (&last["remaining"], &last["before"]),
            (&json!(0), &json!(null))
        );
        let all: Vec<_> = [ids(&one), ids(&two)].concat();
        assert_eq!(all.len(), 75);
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), 75);
        let times: Vec<_> = one
            .iter()
            .chain(&two)
            .filter_map(|(f, _)| f["card"]["archivedAt"].as_str().map(str::to_owned))
            .collect();
        assert!(times.is_sorted_by(|a, b| a >= b), "{times:?}");
        assert_eq!(times.len(), 75);
    }
}

#[tokio::test]
async fn archived_pages_filter_by_title_and_project_and_bind_their_cursor() {
    let (_dir, host, url) = push_host().await;
    seed_archived(&host, "old", 12);
    create(&host, "other", |thread| {
        thread.project_id = Some("q".into())
    });
    set_archived(&host, "other", Some(ARCHIVED));
    let (_hub, _feed) = attach(&host, &peer_archived(4));
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, opted_in()).await;
    let named = one_shot(
        &mut ws,
        "q",
        json!({"kind":"archived","query":" OLD-000 ","limit":3}),
    )
    .await;
    assert_eq!(ids(&named), ["old-0009", "old-0008", "old-0007"]);
    let page = named.last().unwrap().0["pages"][0].clone();
    assert_eq!(
        (&page["totalCount"], &page["remaining"]),
        (&json!(10), &json!(7))
    );
    let scoped = one_shot(
        &mut ws,
        "s",
        json!({"kind":"archived","scopes":[{"projectId":"q"},{"projectId":"p","nodeId":"remote"}]}),
    )
    .await;
    assert_eq!(ids(&scoped).len(), 5);
    assert!(
        ids(&scoped)
            .iter()
            .all(|id| id == "other" || id.starts_with("far-"))
    );
    let created = one_shot(
        &mut ws,
        "c",
        json!({"kind":"archived","sort":"created_at","limit":1}),
    )
    .await;
    assert_eq!(ids(&created).len(), 1);
    let before = page["before"].clone();
    for (sub, request) in [
        ("b1", json!({"kind":"archived","before":before})),
        (
            "b2",
            json!({"kind":"archived","before":before,"query":"far"}),
        ),
        (
            "b3",
            json!({"kind":"archived","before":before,"query":"old-000","sort":"created_at"}),
        ),
        ("b4", json!({"kind":"archived","before":"nonsense"})),
        ("b5", json!({"kind":"archived","sort":"settled"})),
        ("b6", json!({"kind":"archived","limit":101})),
        ("b7", json!({"kind":"archived","limit":0})),
    ] {
        assert!(refused(&mut ws, sub, request).await, "{sub}");
    }
    let next = one_shot(
        &mut ws,
        "n",
        json!({"kind":"archived","before":before,"query":"old-000","limit":3}),
    )
    .await;
    assert_eq!(ids(&next), ["old-0006", "old-0005", "old-0004"]);
}

#[tokio::test]
async fn a_held_back_thread_stays_quiet_until_it_is_unarchived() {
    let (_dir, host, url) = push_host().await;
    create(&host, "active", |_| {});
    seed_archived(&host, "old", 2);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, opted_in()).await;

    broadcast(&host, rename(&host, "old-0000", "renamed"));
    let mut unread = host.store.card(&"old-0000".into()).unwrap();
    unread.unread = true;
    host.cards
        .send(CardUpdate::Refreshed(Arc::new(unread)))
        .unwrap();
    silent(&mut ws, QUIET).await;

    broadcast(&host, set_archived(&host, "old-0000", None));
    let back = read(&mut ws).await;
    assert_eq!(back["card"]["id"], "old-0000");
    assert_eq!(back["card"]["title"], "renamed");
    assert!(back["card"]["archivedAt"].is_null());
    broadcast(&host, rename(&host, "old-0000", "live again"));
    assert_eq!(read(&mut ws).await["card"]["title"], "live again");

    // Archiving a thread the client shows is sent, and the client's copy stays live.
    broadcast(&host, set_archived(&host, "active", Some(ARCHIVED)));
    let gone = read(&mut ws).await;
    assert_eq!(
        (&gone["card"]["id"], &gone["card"]["archivedAt"]),
        (&json!("active"), &json!(ARCHIVED))
    );
    broadcast(&host, rename(&host, "active", "renamed after archive"));
    assert_eq!(
        read(&mut ws).await["card"]["title"],
        "renamed after archive"
    );

    // The next connection's first answer has the unarchived thread and not the newly archived one.
    let mut again = connect(&url).await;
    let shown = ids(&subscribe(&mut again, None, opted_in()).await);
    assert!(shown.contains(&"old-0000".to_owned()));
    assert!(!shown.contains(&"active".to_owned()));

    host.cards
        .send(CardUpdate::Removed {
            thread_id: "old-0001".into(),
            card_seq: 10_000,
        })
        .unwrap();
    let removed = read(&mut ws).await;
    assert_eq!(
        (&removed["type"], &removed["threadId"]),
        (&json!("card_removed"), &json!("old-0001"))
    );
}

#[tokio::test]
async fn a_remote_held_back_thread_stays_quiet_until_it_is_unarchived() {
    for request in [opted_in(), opted_in_fleet()] {
        let (_dir, host, url) = push_host().await;
        let far = peer_archived(3);
        let (_hub, mut feed) = attach(&host, &far);
        let mut ws = connect(&url).await;
        subscribe(&mut ws, None, request).await;
        let mut card = far[0].clone();
        card.title = "renamed".into();
        card.card_seq = 50;
        feed.apply(|p| (p.changed(card.clone()), ()));
        silent(&mut ws, QUIET).await;
        // A page read delivers the newest version, and the card is live from then on.
        let page = one_shot(&mut ws, "a", json!({"kind":"archived","query":"renamed"})).await;
        assert_eq!(ids(&page), ["far-0000"]);
        card.title = "again".into();
        card.card_seq = 51;
        feed.apply(|p| (p.changed(card.clone()), ()));
        assert_eq!(read(&mut ws).await["card"]["title"], "again");
        let mut back = far[1].clone();
        back.archived_at = None;
        back.card_seq = 52;
        feed.apply(|p| (p.changed(back), ()));
        let sent = read(&mut ws).await;
        assert_eq!(sent["card"]["id"], "far-0001");
        assert!(sent["card"]["archivedAt"].is_null());
    }
}

#[tokio::test]
async fn side_chats_and_subagents_travel_with_their_archived_thread() {
    let (_dir, host, url) = push_host().await;
    create(&host, "main", |_| {});
    create(&host, "side", |t| t.side_chat_of = Some("main".into()));
    create(&host, "helper", |t| {
        t.parent = Some(goat2_contracts::ParentRef::new("main".into(), "i".into()))
    });
    create(&host, "helper-side", |t| {
        t.side_chat_of = Some("helper".into())
    });
    create(&host, "open", |_| {});
    create(&host, "open-side", |t| t.side_chat_of = Some("open".into()));
    create(&host, "worker", |t| t.bot_id = Some("bot".into()));
    create(&host, "bot-chat", |t| {
        t.kind = ThreadKind::Bot;
        t.bot_id = Some("bot".into());
    });
    for id in [
        "main",
        "side",
        "helper",
        "helper-side",
        "open-side",
        "worker",
        "bot-chat",
    ] {
        set_archived(&host, id, Some(ARCHIVED));
    }
    let mut ws = connect(&url).await;
    let first = subscribe(&mut ws, None, opted_in()).await;
    // Cards an open thread or a bot's Tasks list reads are still sent.
    let shown: HashSet<_> = ids(&first).into_iter().collect();
    assert_eq!(
        shown,
        HashSet::from(["t", "open", "open-side", "worker", "bot-chat"].map(str::to_owned))
    );
    assert_eq!(archived_pages(&first)[0]["remaining"], 1);

    // A page lists the thread once and brings what belongs to it.
    let mut reader = connect(&url).await;
    subscribe(&mut reader, None, opted_in()).await;
    let page = one_shot(&mut reader, "a", json!({"kind":"archived","query":"main"})).await;
    assert_eq!(page.last().unwrap().0["pages"][0]["totalCount"], 1);
    let family = ["main", "side", "helper", "helper-side"].map(str::to_owned);
    assert_eq!(
        ids(&page).into_iter().collect::<HashSet<_>>(),
        HashSet::from(family.clone())
    );
    // So does a lookup, which is how a link opens an archived thread.
    let mut linked = connect(&url).await;
    subscribe(&mut linked, None, opted_in()).await;
    let looked = one_shot(
        &mut linked,
        "l",
        json!({"kind":"lookup","threadIds":["main"]}),
    )
    .await;
    assert_eq!(
        ids(&looked).into_iter().collect::<HashSet<_>>(),
        HashSet::from(family.clone())
    );

    // Unarchiving the thread also sends what stays archived below it.
    broadcast(&host, set_archived(&host, "main", None));
    let mut sent = HashSet::new();
    while sent.len() < 4 {
        sent.insert(
            read(&mut ws).await["card"]["id"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    assert_eq!(sent, HashSet::from(family));
}

async fn next_ids(ws: &mut Socket, count: usize) -> HashSet<String> {
    let mut sent = HashSet::new();
    while sent.len() < count {
        sent.insert(read(ws).await["card"]["id"].as_str().unwrap().to_owned());
    }
    sent
}

fn set_of(ids: &[&str]) -> HashSet<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

fn seed_family(host: &Fake) {
    create(host, "main", |_| {});
    create(host, "helper", |t| {
        t.parent = Some(goat2_contracts::ParentRef::new("main".into(), "i".into()));
    });
    create(host, "helper-side", |t| {
        t.side_chat_of = Some("helper".into())
    });
    for id in ["main", "helper", "helper-side"] {
        set_archived(host, id, Some(ARCHIVED));
    }
}

/// However the client got the thread, unarchiving it brings the rest of its family.
#[tokio::test]
async fn unarchiving_a_thread_the_client_already_read_still_brings_its_family() {
    for (sub, request) in [
        ("lookup", json!({"kind":"lookup","threadIds":["main"]})),
        ("search", json!({"kind":"search","query":"main"})),
        ("list", json!({"kind":"list","query":"main"})),
        ("archived", json!({"kind":"archived","query":"main"})),
    ] {
        let (_dir, host, url) = push_host().await;
        seed_family(&host);
        let mut ws = connect(&url).await;
        subscribe(&mut ws, None, opted_in()).await;
        let mut have: HashSet<_> = ids(&one_shot(&mut ws, sub, request).await)
            .into_iter()
            .collect();
        assert!(have.contains("main"), "{sub}");
        broadcast(&host, set_archived(&host, "main", None));
        while !have.contains("helper-side") || !have.contains("helper") {
            have.extend(next_ids(&mut ws, 1).await);
        }
    }
}

/// A client drops the answer of a list that closed or a search it replaced, and the host cannot tell.
#[tokio::test]
async fn a_family_that_was_read_before_comes_with_every_later_read() {
    let (_dir, host, url) = push_host().await;
    seed_family(&host);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, opted_in()).await;
    let family = set_of(&["main", "helper", "helper-side"]);
    for (sub, request) in [
        ("a1", json!({"kind":"archived"})),
        ("a2", json!({"kind":"archived"})),
        ("l", json!({"kind":"lookup","threadIds":["main"]})),
        ("s", json!({"kind":"search","query":"main"})),
    ] {
        let read: HashSet<_> = ids(&one_shot(&mut ws, sub, request).await)
            .into_iter()
            .collect();
        assert_eq!(read, family, "{sub}");
    }
    // The client may have none of those, so unarchiving sends the family too.
    broadcast(&host, set_archived(&host, "main", None));
    assert_eq!(next_ids(&mut ws, 3).await, family);
}

/// A read's answer may be dropped, so the first live card of a thread it brought comes with the family, once.
#[tokio::test]
async fn a_refresh_after_a_read_brings_the_family_once() {
    let (_dir, host, url) = push_host().await;
    seed_family(&host);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, opted_in()).await;
    one_shot(&mut ws, "a", json!({"kind":"archived"})).await;
    let mut unread = host.store.card(&"main".into()).unwrap();
    unread.unread = true;
    let refreshed = Arc::new(unread);
    host.cards
        .send(CardUpdate::Refreshed(refreshed.clone()))
        .unwrap();
    assert_eq!(
        next_ids(&mut ws, 3).await,
        set_of(&["main", "helper", "helper-side"])
    );
    host.cards.send(CardUpdate::Refreshed(refreshed)).unwrap();
    assert_eq!(read(&mut ws).await["card"]["id"], "main");
    silent(&mut ws, QUIET).await;
}

/// A bot on one machine launches threads on others, whatever order the machines answer in.
#[tokio::test]
async fn the_work_of_a_bot_on_any_machine_is_sent() {
    for request in [opted_in(), opted_in_fleet()] {
        let (_dir, host, url) = push_host().await;
        let launch: goat2_contracts::LaunchLineage = serde_json::from_value(json!({"kind":"launch","threadId":"far-0000","environmentId":"remote","environmentLabel":null,"threadTitle":null})).unwrap();
        create(&host, "worker", |t| t.launched_by = Some(launch));
        set_archived(&host, "worker", Some(ARCHIVED));
        let mut far = peer_archived(1);
        far[0].kind = ThreadKind::Bot;
        let (_hub, _feed) = attach(&host, &far);
        let mut ws = connect(&url).await;
        let shown: HashSet<_> = ids(&subscribe(&mut ws, None, request).await)
            .into_iter()
            .collect();
        assert_eq!(shown, set_of(&["t", "worker", "far-0000"]));
    }
}

/// A gap hid that the owner was removed: nothing else would bring what it owned.
#[tokio::test]
async fn a_remote_gap_that_hid_a_removal_still_brings_the_family() {
    for request in [opted_in(), opted_in_fleet()] {
        let (_dir, host, url) = push_host().await;
        let mut far = peer_archived(3);
        far[1].side_chat_of = Some("far-0000".into());
        let (hub, mut feed) = attach(&host, &far);
        let mut ws = connect(&url).await;
        subscribe(&mut ws, None, request).await;
        // One gone thread, and enough changes that the subscription falls behind and catches up from its cursor.
        let mut busy = far[2].clone();
        feed.apply(|p| (p.removed("far-0000".into(), 200), ()));
        for i in 0..4096_u64 {
            busy.card_seq = 300 + i;
            feed.apply(|p| (p.changed(busy.clone()), ()));
        }
        let mut have = HashSet::new();
        while !have.contains("far-0001") {
            let frame = read(&mut ws).await;
            if let Some(id) = frame["card"]["id"].as_str() {
                have.insert(id.to_owned());
            }
        }
        drop(hub);
    }
}

#[tokio::test]
async fn unarchiving_in_the_middle_or_removing_the_owner_brings_the_rest() {
    let (_dir, host, url) = push_host().await;
    seed_family(&host);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, opted_in()).await;
    // The helper names its parent, and its side chat belongs to it.
    broadcast(&host, set_archived(&host, "helper", None));
    assert_eq!(
        next_ids(&mut ws, 3).await,
        set_of(&["helper", "helper-side", "main"])
    );
    silent(&mut ws, QUIET).await;

    let mut other = connect(&url).await;
    set_archived(&host, "helper", Some(ARCHIVED));
    subscribe(&mut other, None, opted_in()).await;
    host.cards
        .send(CardUpdate::Removed {
            thread_id: "main".into(),
            card_seq: 10_000,
        })
        .unwrap();
    assert_eq!(read(&mut other).await["type"], "card_removed");
    assert_eq!(
        next_ids(&mut other, 2).await,
        set_of(&["helper", "helper-side"])
    );
}

/// Notifications, moves and titles of a live thread look up the threads it names.
#[tokio::test]
async fn archived_threads_that_a_live_thread_names_are_sent() {
    let (_dir, host, url) = push_host().await;
    let launched_by = |id: &str,
                       via: Option<&str>,
                       node: Option<&str>|
     -> Option<goat2_contracts::LaunchLineage> {
        let mut launch = json!({"kind":"launch","threadId":id,"environmentId":node,"environmentLabel":null,"threadTitle":null});
        if let Some(via) = via {
            launch["via"] = json!(via);
        }
        Some(serde_json::from_value(launch).unwrap())
    };
    for id in ["root", "launcher", "unrelated"] {
        let up = (id == "launcher")
            .then(|| launched_by("root", None, None))
            .flatten();
        create(&host, id, |t| t.launched_by = up);
        set_archived(&host, id, Some(ARCHIVED));
    }
    create(&host, "bot-chat", |t| {
        t.kind = ThreadKind::Bot;
        t.bot_id = Some("bot".into());
    });
    create(&host, "live", |t| {
        t.launched_by = launched_by("launcher", None, None)
    });
    let mut far = peer_archived(3);
    far[0].launched_by = launched_by("live", Some("delegate_task"), Some("this-host"));
    far[1].launched_by = launched_by("bot-chat", None, Some("this-host"));
    let (_hub, _feed) = attach(&host, &far);
    let mut ws = connect(&url).await;
    let shown: HashSet<_> = ids(&subscribe(&mut ws, None, opted_in()).await)
        .into_iter()
        .collect();
    assert_eq!(
        shown,
        set_of(&[
            "t", "live", "launcher", "root", "bot-chat", "far-0000", "far-0001"
        ])
    );
    // A thread that starts later from an archived one brings it too, also when only a read sent that one before.
    one_shot(&mut ws, "a", json!({"kind":"archived","query":"unrelated"})).await;
    create(&host, "late", |t| {
        t.launched_by = launched_by("unrelated", None, None)
    });
    broadcast(&host, host.store.card(&"late".into()).unwrap());
    assert_eq!(next_ids(&mut ws, 2).await, set_of(&["late", "unrelated"]));
}

#[tokio::test]
async fn a_gap_that_hid_an_unarchive_still_brings_the_family() {
    let (_dir, host, url) = push_host().await;
    seed_family(&host);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, opted_in()).await;
    set_archived(&host, "main", None);
    host.cards
        .send(CardUpdate::Reset(ResetReason::TooFarBehind))
        .unwrap();
    let frames = until_type(&mut ws, "cards_caught_up").await;
    assert_eq!(
        ids(&frames).into_iter().collect::<HashSet<_>>(),
        set_of(&["main", "helper", "helper-side"])
    );
    // Archived again, the thread stays live: the client shows it.
    broadcast(&host, set_archived(&host, "main", Some(ARCHIVED)));
    assert_eq!(read(&mut ws).await["card"]["archivedAt"], ARCHIVED);
}

#[tokio::test]
async fn catching_up_after_a_gap_keeps_archived_threads_back() {
    let (_dir, host, url) = push_host().await;
    create(&host, "active", |_| {});
    seed_archived(&host, "old", 3);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, opted_in()).await;
    rename(&host, "active", "changed in the gap");
    rename(&host, "old-0000", "changed in the gap");
    set_archived(&host, "old-0001", None);
    host.cards
        .send(CardUpdate::Reset(ResetReason::TooFarBehind))
        .unwrap();
    let frames = until_type(&mut ws, "cards_caught_up").await;
    assert_eq!(
        ids(&frames).into_iter().collect::<HashSet<_>>(),
        HashSet::from(["active".to_owned(), "old-0001".to_owned()])
    );
    let page = one_shot(&mut ws, "a", json!({"kind":"archived","query":"gap"})).await;
    assert_eq!(ids(&page), ["old-0000"]);
}

#[tokio::test]
async fn a_full_reset_answers_without_archived_threads_again() {
    let (_dir, host, url) = push_host().await;
    create(&host, "active", |_| {});
    seed_archived(&host, "old", 3);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, opted_in()).await;
    one_shot(&mut ws, "a", json!({"kind":"archived"})).await;
    host.store.delete(&"old-0000".into()).unwrap();
    host.cards
        .send(CardUpdate::Reset(ResetReason::ThreadMissing))
        .unwrap();
    let frames = until_type(&mut ws, "cards_caught_up").await;
    assert_eq!(frames[0].0["type"], "cards_reset");
    assert!(ids(&frames).iter().all(|id| !id.starts_with("old-")));
    assert_eq!(archived_pages(&frames)[0]["remaining"], 2);
}

#[tokio::test]
async fn a_machine_that_syncs_late_or_leaves_updates_its_archived_count_only() {
    for request in [opted_in(), opted_in_fleet()] {
        let (_dir, host, url) = push_host().await;
        seed_archived(&host, "old", 2);
        let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
        *host.remote.lock().unwrap() = Some(hub.clone());
        let mut ws = connect(&url).await;
        subscribe(&mut ws, None, request).await;
        let mut feed = hub.attach(machine("remote")).unwrap();
        let mut far = peer_archived(4);
        far.extend(peer_roots(1).into_iter().map(|mut card| {
            card.card_seq = 90;
            card
        }));
        sync(&mut feed, &far);
        let mut frames = until_type(&mut ws, "cards_caught_up").await;
        while !ids(&frames).contains(&"p-0000".to_owned()) {
            frames = until_type(&mut ws, "cards_caught_up").await;
        }
        assert_eq!(ids(&frames), ["p-0000"]);
        assert!(
            archived_pages(&frames)
                .iter()
                .any(|page| page["nodeId"] == "remote" && page["remaining"] == 4)
        );
        assert!(hub.forget("remote"));
        until_type(&mut ws, "cards_caught_up").await;
        let page = one_shot(&mut ws, "a", json!({"kind":"archived"})).await;
        assert_eq!(page.last().unwrap().0["pages"][0]["totalCount"], 2);
    }
}

#[tokio::test]
async fn title_search_and_lookup_reach_archived_threads() {
    let (_dir, host, url) = push_host().await;
    seed_archived(&host, "old", 3);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, opted_in()).await;
    let search = one_shot(&mut ws, "s", json!({"kind":"search","query":"old-0001"})).await;
    assert_eq!(ids(&search), ["old-0001"]);
    let lookup = one_shot(
        &mut ws,
        "l",
        json!({"kind":"lookup","threadIds":["old-0002"]}),
    )
    .await;
    assert_eq!(ids(&lookup), ["old-0002"]);
}

/// The initial window and projectPage.next agree about which roots page, with archived children in the family.
#[tokio::test]
async fn project_pages_still_cover_every_root_with_archived_children_held_back() {
    let (_dir, host, url) = push_host().await;
    seed_project(&host, "p", 15);
    let launch: goat2_contracts::LaunchLineage = serde_json::from_value(json!({"kind":"launch","threadId":"p-0000","environmentId":null,"environmentLabel":null,"threadTitle":null})).unwrap();
    create(&host, "launched", |t| t.launched_by = Some(launch));
    set_archived(&host, "launched", Some(ARCHIVED));
    let mut ws = connect(&url).await;
    let first = subscribe(&mut ws, None, opted_in()).await;
    let page = metadata(&first)["pages"][0].clone();
    let next = one_shot(
        &mut ws,
        "n",
        json!({"kind":"next","projectId":"p","before":page["before"]}),
    )
    .await;
    let roots: Vec<_> = [ids(&first), ids(&next)]
        .concat()
        .into_iter()
        .filter(|id| id.starts_with("p-"))
        .collect();
    assert_eq!(roots.len(), 15);
    assert_eq!(roots.iter().collect::<HashSet<_>>().len(), 15);
}

#[test]
fn archived_paging_is_opt_in_on_the_wire_and_advertised() {
    let plain = json!({"kind":"initial"});
    let request: ProjectCardRequest = serde_json::from_value(plain.clone()).unwrap();
    assert_eq!(serde_json::to_value(&request).unwrap(), plain);
    for wire in [
        json!({"kind":"initial","archivedPages":true}),
        json!({"kind":"archived"}),
        json!({"kind":"archived","query":"x","sort":"created_at","limit":100,"before":"c","scopes":[{"projectId":"p"}]}),
    ] {
        let request: ProjectCardRequest = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&request).unwrap(), wire);
    }
}

/// `foldDescendants` and `archivedPages` on one subscription.
mod with_folding {
    include!("project_pages_archived_fold_tests.rs");
}
