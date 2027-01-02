use super::*;
use goat2_contracts::ParentRef;

/// `root` launched 14 threads. Each of the two oldest once had two subagents, and `root` had 30.
fn family() -> Vec<ThreadCard> {
    let mut cards = Vec::new();
    let mut add = |id: String, owner: Option<(&str, bool)>, total: u32| {
        let seq = cards.len() as u64 + 1;
        let mut card = remote_card(&id, seq);
        card.kind = ThreadKind::User;
        card.project_id = Some("p".into());
        card.repository_key = Some("repo".into());
        card.status = goat2_contracts::ThreadStatus::Idle;
        card.children = goat2_contracts::ChildCounts {
            total,
            done: total,
            ..Default::default()
        };
        card.updated_at = format!("2026-12-01T10:{:02}:{:02}Z", seq / 60, seq % 60);
        match owner {
            Some((owner, true)) => {
                card.kind = ThreadKind::Worker;
                card.parent = Some(ParentRef::new(owner.into(), "item".into()));
            }
            Some((owner, false)) => {
                card.launched_by = Some(serde_json::from_value(json!({"kind":"launch","threadId":owner,"environmentId":null,"environmentLabel":null,"threadTitle":null})).unwrap());
            }
            None => {}
        }
        cards.push(card);
    };
    add("root".into(), None, 30);
    for i in 0..30 {
        add(format!("sub-{i:02}"), Some(("root", true)), 0);
    }
    for i in 0..14 {
        add(
            format!("launch-{i:02}"),
            Some(("root", false)),
            if i < 2 { 2 } else { 0 },
        );
    }
    for owner in ["launch-00", "launch-01"] {
        for i in 0..2 {
            add(format!("{owner}-sub-{i}"), Some((owner, true)), 0);
        }
    }
    cards
}

fn folded_request() -> Value {
    json!({"type":"subscribe_cards","subId":"live","includeRemote":true,"projectPage":{"kind":"initial","launchChildren":true,"crossMachineLaunchChildren":true,"foldDescendants":true}})
}

fn ids(frames: &[(Value, usize)]) -> HashSet<String> {
    frames
        .iter()
        .filter_map(|(f, _)| f["card"]["id"].as_str().map(str::to_owned))
        .collect()
}

fn page<'a>(frames: &'a [(Value, usize)], owner: &str, subagents: bool) -> &'a Value {
    frames
        .iter()
        .rev()
        .filter(|(f, _)| f["type"] == "card_page")
        .flat_map(|(f, _)| f["pages"].as_array().unwrap())
        .find(|p| {
            p["parentThreadId"] == owner && p["subagents"].as_bool().unwrap_or(false) == subagents
        })
        .unwrap_or_else(|| panic!("no page of {owner}"))
}

/// Everything up to the next page update.
async fn update(ws: &mut Socket) -> Vec<(Value, usize)> {
    let frames = until_type(ws, "card_page").await;
    assert_eq!(frames.last().unwrap().0["update"], true);
    assert_eq!(frames.last().unwrap().0["subId"], "live");
    frames
}

async fn children(ws: &mut Socket, extra: Value) -> Vec<(Value, usize)> {
    let mut request =
        json!({"kind":"children","parentThreadId":"root","nodeId":"peer","before":null});
    request
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    write(
        ws,
        json!({"type":"subscribe_cards","subId":"read","includeRemote":true,"projectPage":request}),
    )
    .await;
    let frames = until_type(ws, "card_page").await;
    assert_eq!(frames.last().unwrap().0["subId"], "read");
    frames
}

struct Peer {
    host: Arc<Fake>,
    hub: Arc<RemoteCards>,
    feed: Feed,
    url: String,
    cards: Vec<ThreadCard>,
    _dir: tempfile::TempDir,
}

async fn peer() -> Peer {
    let (dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("peer")).unwrap();
    let cards = family();
    sync(&mut feed, &cards);
    Peer {
        host,
        hub,
        feed,
        url,
        cards,
        _dir: dir,
    }
}

impl Peer {
    fn change(&mut self, id: &str, edit: impl FnOnce(&mut ThreadCard)) {
        let seq = self.cards.iter().map(|c| c.card_seq).max().unwrap() + 1;
        let card = self.cards.iter_mut().find(|c| c.id.0 == id).unwrap();
        card.card_seq = seq;
        edit(card);
        let card = card.clone();
        self.feed.apply(|p| (p.changed(card), ()));
    }
}

#[tokio::test]
async fn the_first_answer_leaves_out_finished_descendants_only_for_a_client_that_asks() {
    let peer = peer().await;
    let mut old = connect(&peer.url).await;
    let mut request = folded_request();
    request["projectPage"]
        .as_object_mut()
        .unwrap()
        .remove("foldDescendants");
    let before = subscribe(&mut old, None, request).await;
    // Every subagent, and the two launched threads that once had one: only two launches are held back.
    assert_eq!(ids(&before).len(), 1 + peer.cards.len() - 2);
    let wire = before
        .iter()
        .map(|(f, _)| f.to_string())
        .collect::<String>();
    for field in ["\"subagents\"", "\"unreadCount\"", "\"update\""] {
        assert!(
            !wire.contains(field),
            "{field} in an answer without the opt-in"
        );
    }

    let mut ws = connect(&peer.url).await;
    let first = subscribe(&mut ws, None, folded_request()).await;
    let shown = ids(&first);
    assert_eq!(
        shown.len(),
        12,
        "the local thread, root and its ten newest launches: {shown:?}"
    );
    let launches = page(&first, "root", false);
    assert_eq!(
        (&launches["remaining"], &launches["totalCount"]),
        (&json!(4), &json!(14))
    );
    assert!(launches.get("unreadCount").is_none());
    let subagents = page(&first, "root", true);
    assert_eq!(
        (&subagents["remaining"], &subagents["nodeId"]),
        (&json!(30), &json!("peer"))
    );
    assert!(bytes(&first) * 3 < bytes(&before));
    // A held thread's own page comes with the thread.
    assert!(
        !first
            .iter()
            .any(|(f, _)| f.to_string().contains("\"parentThreadId\":\"launch-00\""))
    );

    let read = children(&mut ws, json!({"subagents":true})).await;
    assert_eq!(ids(&read).len(), 30);
    assert_eq!(page(&read, "root", true)["remaining"], 0);
    let read = children(&mut ws, json!({})).await;
    assert_eq!(ids(&read).len(), 4);
    let follow = update(&mut ws).await;
    assert_eq!(page(&follow, "launch-00", true)["remaining"], 2);
    assert_eq!(page(&follow, "launch-01", true)["remaining"], 2);
}

#[tokio::test]
async fn a_running_descendant_brings_its_owners_and_a_read_state_change_moves_only_the_count() {
    let mut peer = peer().await;
    let mut ws = connect(&peer.url).await;
    subscribe(&mut ws, None, folded_request()).await;
    peer.change("launch-01", |c| c.unread = true);
    let counted = update(&mut ws).await;
    assert!(ids(&counted).is_empty(), "an unread thread stays held");
    assert_eq!(page(&counted, "root", false)["unreadCount"], 1);
    assert_eq!(page(&counted, "root", false)["remaining"], 4);
    let unread = children(&mut ws, json!({"unreadOnly":true})).await;
    assert_eq!(ids(&unread), HashSet::from(["launch-01".to_owned()]));
    assert!(page(&unread, "root", false).get("unreadCount").is_none());
    update(&mut ws).await;

    peer.change("launch-00-sub-1", |c| {
        c.status = goat2_contracts::ThreadStatus::Running;
        c.active_run_id = Some("run".into());
    });
    let woke = update(&mut ws).await;
    assert_eq!(
        ids(&woke),
        HashSet::from(["launch-00".to_owned(), "launch-00-sub-1".to_owned()])
    );
    assert_eq!(page(&woke, "root", false)["remaining"], 2);
    assert_eq!(page(&woke, "launch-00", true)["remaining"], 1);
}

#[tokio::test]
async fn a_lookup_brings_the_owners_on_the_live_subscription() {
    let peer = peer().await;
    let mut ws = connect(&peer.url).await;
    subscribe(&mut ws, None, folded_request()).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"look","includeRemote":true,"projectPage":{"kind":"lookup","threadIds":["launch-00-sub-0"],"nodeId":"peer"}})).await;
    let answer = until_type(&mut ws, "card_page").await;
    let (follow, answer) = if answer.last().unwrap().0["subId"] == "live" {
        (answer, until_type(&mut ws, "card_page").await)
    } else {
        (update(&mut ws).await, answer)
    };
    let on = |frames: &[(Value, usize)], sub: &str| -> HashSet<String> {
        frames
            .iter()
            .filter(|(f, _)| f["subId"] == sub)
            .filter_map(|(f, _)| f["card"]["id"].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(
        on(&answer, "look"),
        HashSet::from(["launch-00-sub-0".to_owned()])
    );
    let named: HashSet<String> = on(&answer, "live")
        .into_iter()
        .chain(on(&follow, "live"))
        .collect();
    assert_eq!(named, HashSet::from(["launch-00".to_owned()]));
    assert_eq!(page(&follow, "root", false)["remaining"], 3);
}

#[tokio::test]
async fn frames_dropped_in_an_overflow_come_back_with_every_page() {
    let mut peer = peer().await;
    let mut ws = connect(&peer.url).await;
    subscribe(&mut ws, None, folded_request()).await;
    peer.change("launch-00-sub-1", |c| c.open_asks = 1);
    update(&mut ws).await;
    assert_eq!(peer.host.overflow.trigger(), 1);
    // Nothing reaches the client until the recovery answers its cursor. A launcher archived meanwhile
    // sends what it held, as it would live.
    peer.change("root", |c| {
        c.archived_at = Some("2026-12-02T00:00:00Z".into())
    });
    let mut again = until_type(&mut ws, "card_page").await;
    while !ids(&again).contains("launch-00") || !again.iter().any(|(f, _)| f["update"] == true) {
        again.extend(until_type(&mut ws, "card_page").await);
    }
    assert!(ids(&again).contains("launch-00-sub-1"));
    assert_eq!(page(&again, "root", false)["remaining"], 0);
    assert_eq!(page(&again, "root", true)["remaining"], 30);
    for held in ["launch-01", "launch-02", "launch-03"] {
        assert!(ids(&again).contains(held), "{held} lost its group");
    }
}

#[tokio::test]
async fn a_machine_that_starts_over_or_leaves_keeps_the_other_counts() {
    let mut peer = peer().await;
    let mut other = peer.hub.attach(machine("other")).unwrap();
    let across: Vec<ThreadCard> = (0..12)
        .map(|i| {
            let mut card = peer.cards[31].clone();
            card.id = ThreadId::from(format!("across-{i:02}"));
            card.card_seq = i + 1;
            card.updated_at = format!("2026-11-01T10:00:{i:02}Z");
            card.children = Default::default();
            card.launched_by = Some(serde_json::from_value(json!({"kind":"launch","threadId":"root","environmentId":"peer","environmentLabel":null,"threadTitle":null})).unwrap());
            card
        })
        .collect();
    sync(&mut other, &across);
    let mut ws = connect(&peer.url).await;
    let first = subscribe(&mut ws, None, folded_request()).await;
    assert_eq!(page(&first, "root", false)["remaining"], 16);
    assert!(peer.hub.forget("other"));
    let left = update(&mut ws).await;
    assert_eq!(page(&left, "root", false)["remaining"], 4);

    assert!(peer.hub.forget("peer"));
    peer.feed = peer.hub.attach(machine("peer")).unwrap();
    let cards = peer.cards.clone();
    sync(&mut peer.feed, &cards);
    let mut again = Vec::new();
    while !ids(&again).contains("root") {
        again.extend(until_type(&mut ws, "cards_caught_up").await);
    }
    assert_eq!(page(&again, "root", true)["remaining"], 30);
    assert_eq!(page(&again, "root", false)["remaining"], 4);
}

/// A subscription driven step by step, so a frame is dropped or an event missed at one exact point.
struct Steps {
    host: Arc<dyn WsHost>,
    side: RemoteSide,
    client: CardsClient,
    tx: Tx,
    raw: tokio::sync::mpsc::UnboundedReceiver<Outgoing>,
}

impl Steps {
    async fn start(host: &Arc<Fake>, hub: &Arc<RemoteCards>) -> Self {
        let host: Arc<dyn WsHost> = host.clone();
        let (sender, raw) = tokio::sync::mpsc::unbounded_channel();
        let mut steps = Self {
            side: RemoteSide::new(host.clone(), hub.clone(), false, Duration::from_secs(120)),
            host,
            client: CardsClient {
                local_management: false,
                pages: Some(
                    crate::ws::project_pages::ProjectFeed::new(None, true, true, true, false, None)
                        .ok()
                        .unwrap(),
                ),
                cursor: None,
                event_log_id: None,
                bots: HashSet::new(),
                policy: None,
                held: Default::default(),
                local_sent: None,
                known: None,
                whole_next: true,
                pages_due: None,
            },
            tx: Tx::new(sender, 64 << 20).for_subscription(),
            raw,
        };
        steps.answer().await;
        steps
    }

    /// The first answer, or the one after an overflow.
    async fn answer(&mut self) {
        cards_answer(
            &self.host,
            &self.tx.unbounded(),
            "live",
            &mut self.client,
            Some(&mut self.side),
            None,
        )
        .await;
    }

    fn caught_up(&mut self) {
        self.side.caught_up(&self.tx, "live", &mut self.client);
    }

    fn events(&mut self) {
        while let Ok(event) = self.side.rx.try_recv() {
            assert!(
                self.side
                    .on_event(event, &self.tx, "live", &mut self.client)
            );
        }
    }

    fn frames(&mut self) -> Vec<(Value, usize)> {
        let mut out = Vec::new();
        while let Ok(frame) = self.raw.try_recv() {
            let text = frame.into_text();
            out.push((serde_json::from_str(&text).unwrap(), text.len()));
        }
        out
    }
}

#[tokio::test]
async fn an_overflow_that_drops_a_late_sync_starts_that_machine_over() {
    let (_dir, host, _url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("peer")).unwrap();
    // The deadline passes when one launched thread is here and its launcher is not: it is a row of its own.
    let mut cards = family();
    let early = cards.iter().position(|c| c.id.0 == "launch-00").unwrap();
    cards[..=early].rotate_right(1);
    for (i, card) in cards.iter_mut().enumerate() {
        card.card_seq = i as u64 + 1;
    }
    let first = cards[0].clone();
    feed.apply(|p| (p.changed(first), ()));
    let mut steps = Steps::start(&host, &hub).await;
    steps.caught_up();
    assert!(ids(&steps.frames()).contains("launch-00"));

    steps.tx.mark_behind();
    sync(&mut feed, &cards);
    steps.events();
    assert!(steps.frames().is_empty(), "the late sync is dropped");
    steps.tx.wait_drained().await;
    steps.answer().await;
    let again = steps.frames();
    assert!(
        again
            .iter()
            .any(|(f, _)| f["type"] == "cards_reset" && f["machine"]["nodeId"] == "peer")
    );
    let shown = ids(&again);
    assert!(
        shown.contains("root") && !shown.contains("launch-00"),
        "{shown:?}"
    );
    assert_eq!(page(&again, "root", false)["remaining"], 4);
    assert_eq!(page(&again, "root", true)["remaining"], 30);
}

#[tokio::test]
async fn a_machine_whose_arrival_was_missed_before_the_first_caught_up_is_folded() {
    let (_dir, host, _url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let _slow = hub.attach(machine("slow")).unwrap();
    let mut steps = Steps::start(&host, &hub).await;
    steps.frames();
    let mut feed = hub.attach(machine("peer")).unwrap();
    sync(&mut feed, &family());
    // The receiver lagged: the catch-up starts from what this subscription was sent.
    steps.side.rx = hub.subscribe();
    let mut after = steps.side.local.clone().unwrap();
    after.remotes = steps.side.delivered();
    let full = steps.tx.unbounded();
    steps.side.answer(
        &full,
        "live",
        Some(&after),
        None,
        steps.client.pages.as_mut(),
    );
    steps.caught_up();
    let frames = steps.frames();
    assert_eq!(
        ids(&frames).len(),
        11,
        "root and its ten newest launches: {:?}",
        ids(&frames)
    );
    assert_eq!(page(&frames, "root", false)["remaining"], 4);
    assert_eq!(page(&frames, "root", true)["remaining"], 30);
}

#[tokio::test]
async fn descendant_reads_need_the_subscription_that_holds_them() {
    let peer = peer().await;
    let mut ws = connect(&peer.url).await;
    subscribe(&mut ws, None, initial_request()).await;
    for extra in ["subagents", "unreadOnly"] {
        write(&mut ws, json!({"type":"subscribe_cards","subId":extra,"includeRemote":true,"projectPage":{"kind":"children","parentThreadId":"root","nodeId":"peer","before":null, extra: true}})).await;
        assert_eq!(read(&mut ws).await["code"], "bad_frame");
    }
}

fn initial_request() -> Value {
    json!({"type":"subscribe_cards","subId":"live","includeRemote":true,"projectPage":{"kind":"initial"}})
}

/// The host the coordinator measured held 3,534 cards, 2,390 of them finished subagents. This fleet has the same
/// proportions: five coordinators, 850 launched threads (six in ten once had subagents) and 250 plain roots.
#[tokio::test]
async fn a_fleet_like_the_measured_one_starts_with_a_fraction_of_its_cards() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(5000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("peer")).unwrap();
    let template = family();
    let (root, sub, launched) = (&template[0], &template[1], &template[31]);
    let mut cards: Vec<ThreadCard> = Vec::new();
    let mut add = |mut card: ThreadCard, id: String, total: u32| {
        card.id = ThreadId::from(id);
        card.card_seq = cards.len() as u64 + 1;
        card.children = goat2_contracts::ChildCounts {
            total,
            done: total,
            ..Default::default()
        };
        card.updated_at = format!(
            "2026-11-{:02}T10:{:02}:{:02}Z",
            1 + cards.len() / 3600,
            cards.len() / 60 % 60,
            cards.len() % 60
        );
        cards.push(card);
    };
    let child_of = |owner: &str| {
        let mut card = sub.clone();
        card.parent = Some(ParentRef::new(owner.into(), "item".into()));
        card
    };
    let mut subagents = 0;
    for c in 0..5 {
        let owner = format!("coordinator-{c}");
        add(root.clone(), owner.clone(), 70);
        for i in 0..70 {
            add(child_of(&owner), format!("{owner}-sub-{i}"), 0);
            subagents += 1;
        }
        for i in 0..170 {
            let id = format!("{owner}-launch-{i}");
            let had = if i % 10 < 6 { 4 } else { 0 };
            let mut card = launched.clone();
            card.launched_by = Some(serde_json::from_value(json!({"kind":"launch","threadId":owner,"environmentId":null,"environmentLabel":null,"threadTitle":null})).unwrap());
            card.unread = i % 7 == 0;
            add(card, id.clone(), had);
            for n in 0..had {
                add(child_of(&id), format!("{id}-sub-{n}"), 0);
                subagents += 1;
            }
        }
    }
    for i in 0..250 {
        add(root.clone(), format!("plain-{i}"), 0);
    }
    assert_eq!((cards.len(), subagents), (3_495, 2_390));
    sync(&mut feed, &cards);
    let mut measured = Vec::new();
    for fold in [false, true] {
        let mut request = folded_request();
        if !fold {
            request["projectPage"]
                .as_object_mut()
                .unwrap()
                .remove("foldDescendants");
        }
        let mut ws = connect(&url).await;
        let started = std::time::Instant::now();
        let answer = subscribe(&mut ws, None, request).await;
        eprintln!(
            "fold {fold}: {} cards, {} JSON bytes, {:?}",
            ids(&answer).len(),
            bytes(&answer),
            started.elapsed()
        );
        measured.push((ids(&answer).len(), bytes(&answer)));
    }
    let ((all, all_bytes), (some, some_bytes)) = (measured[0], measured[1]);
    assert!(
        some * 20 < all && some_bytes * 15 < all_bytes,
        "{measured:?}"
    );
}
