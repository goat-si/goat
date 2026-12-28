//! The inbox feed through the real host (docs/structure/71 I-1, lane E): one host task computes the
//! inbox once per change and publishes it to every subscribe_inbox; card churn outside the inbox
//! fields never recomputes it, and an unchanged list is never published.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, InputMode, ItemId, ThreadId};
use goat2_host::api::{Caller, McpHost, SurfaceResult, WsHost};
use goat2_host::bot::decisions;
use goat2_host::core::inbox_feed::{InboxItems, InboxState};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineEvent;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript, assistant_item};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use tokio::sync::watch;

struct T {
    host: Host,
    fake: FakeEngine,
    _dir: tempfile::TempDir,
}

fn options(path: std::path::PathBuf, generation: u64) -> HostOptions {
    HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(path, generation, "ui-token".into(), "/tmp".into())
    }
}

async fn setup() -> T {
    setup_with(|_| {}).await
}

/// A host with test options changed by `change`.
async fn setup_with(change: impl FnOnce(&mut HostOptions)) -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let mut opts = options(path, 1);
    change(&mut opts);
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    T {
        host,
        fake,
        _dir: dir,
    }
}

/// The same data folder in a new host (a restart).
async fn reopen(t: T) -> T {
    reopen_with(t, |_| {}).await
}

/// [reopen], with `before_start` run on the data folder after the store opened and before the
/// host starts (and computes its first inbox).
async fn reopen_with(t: T, before_start: impl FnOnce(&std::path::Path)) -> T {
    let T { host, fake, _dir } = t;
    host.shutdown().await;
    drop(host);
    let path = _dir.path().to_path_buf();
    let (store, report) = LaneAStore::open(&path).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(
        options(path, 2),
        Arc::new(store),
        Arc::new(fake.clone()),
        stall,
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    before_start(_dir.path());
    host.start(&settled).await.unwrap();
    T { host, fake, _dir }
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn bot(t: &T) -> ThreadId {
    t.host
        .bots()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap()
        .session_thread_id
}

fn running(t: &T, id: &ThreadId) -> bool {
    t.fake.active_turn(id).is_some()
}

async fn say(t: &T, id: &ThreadId, key: &str, text: &str) {
    t.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
            text: text.into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
}

async fn caller(t: &T, id: &ThreadId) -> Caller {
    let token = t
        .fake
        .calls()
        .into_iter()
        .rev()
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        })
        .unwrap();
    let grant = t.host.mcp().grant(&token).unwrap();
    let start = Instant::now();
    loop {
        if let Ok(c) = t.host.mcp().caller(&grant).await {
            return c;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn start_worker(t: &T, me: &Caller, task: &str) -> ThreadId {
    let started = t
        .host
        .mcp()
        .thread_start(
            me,
            goat2_host::api::ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: task.into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    ThreadId::new(value["started"]["childThreadId"].as_str().unwrap())
}

fn decision_args(summary: &str) -> goat2_host::api::RequestAskArgs {
    let opt = |id: &str, label: &str| goat2_contracts::DecisionOption {
        id: id.into(),
        label: label.into(),
        consequence: format!("{label} it is"),
    };
    goat2_host::api::RequestAskArgs {
        kind: goat2_host::api::AskKind::Decision,
        summary: summary.into(),
        detail: None,
        options: vec![opt("a", "A"), opt("b", "B")],
        recommended: None,
        questions: Vec::new(),
        expires_at: None,
        non_blocking: None,
        client_request_id: None,
    }
}

/// A user thread's creation, written straight to the store (no run, no engine).
fn quiet_thread(title: &str) -> goat2_contracts::ThreadCreated {
    goat2_contracts::ThreadCreated {
        capability_ceiling: None,
        kind: goat2_contracts::ThreadKind::User,
        title: title.into(),
        project_id: None,
        bot_id: None,
        parent: None,
        engine: goat2_contracts::EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: goat2_contracts::ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: goat2_contracts::FollowUpMode::Steer,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

/// An open request of `kind` as the store records it.
fn open_request(
    kind: goat2_contracts::RequestKind,
    request_id: &str,
    run_id: Option<&str>,
) -> goat2_contracts::LogEvent {
    goat2_contracts::LogEvent::RequestOpened(goat2_contracts::RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: goat2_contracts::RequestId::new(request_id),
        run_id: run_id.map(goat2_contracts::RunId::new),
        item_id: None,
        kind,
        summary: format!("{request_id}?"),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    })
}

/// The next list the feed publishes.
async fn next(rx: &mut watch::Receiver<InboxState>) -> InboxItems {
    tokio::time::timeout(Duration::from_secs(5), rx.changed())
        .await
        .expect("no inbox published")
        .unwrap();
    rx.borrow_and_update().as_ref().unwrap().clone()
}

/// Lists published since the last read (0 or 1: a watch keeps the newest), marked read.
fn lists_since(rx: &mut watch::Receiver<InboxState>) -> usize {
    let changed = rx.has_changed().unwrap();
    rx.borrow_and_update();
    usize::from(changed)
}

/// Waits for the feed to settle (it has taken in every card the store announced, every poke and
/// route change, and has nothing owed, waiting or running: a milestone, never a quiet window);
/// the recompute count then.
async fn settled_recomputes(t: &T) -> u64 {
    let start = Instant::now();
    while !t.host.inbox_feed_settled() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the inbox feed never settled"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    t.host.inbox_recomputes()
}

/// No list beyond the ones already read once the feed has settled.
async fn no_more_lists(t: &T, rx: &mut watch::Receiver<InboxState>) -> usize {
    settled_recomputes(t).await;
    lists_since(rx)
}

/// The inbox folds only threads whose card shows needsYou (decisions::inbox). A resend hold, a
/// usage limit and a screen handoff, open requests no agent asks for, on threads with no run and nothing
/// else open, are both in the feed's first list after a restart (cards from the index): the
/// store's "open request <=> needsYou" invariant covers them.
#[tokio::test]
async fn resend_holds_and_usage_limits_on_quiet_threads_are_in_the_feed() {
    use goat2_contracts::RequestKind;
    use goat2_host::store::ThreadStore;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    {
        let (store, _) = LaneAStore::open(&path).unwrap();
        // A resend hold as the host opens one (its run may not have reached the engine); the
        // restart below settles that run, so the thread is left with the hold alone.
        let held = ThreadId::new("resend-held");
        store.create(&held, quiet_thread("resend-held")).unwrap();
        let input = goat2_contracts::LogEvent::InputAccepted(goat2_contracts::InputAccepted {
            context_records: Vec::new(),
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            input_id: goat2_contracts::InputId::new("in-1"),
            from: goat2_contracts::InputSource::User,
            mode: InputMode::Followup,
            text: "hi".into(),
            attachments: Vec::new(),
            client_request_id: "k-1".into(),
            starts_run: false,
            kind: None,
            source: None,
            request_hash: None,
            model_override: None,
            quoted_message: None,
            trigger: None,
        });
        let started = goat2_contracts::LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: goat2_contracts::RunId::new("run-1"),
            input_ids: vec![goat2_contracts::InputId::new("in-1")],
            generation: 1,
            engine_ref: None,
        });
        store.append(&held, vec![input, started]).unwrap();
        let hold = open_request(RequestKind::Resend, "resend:run-1", Some("run-1"));
        let card = store.append(&held, vec![hold]).unwrap().card;
        assert!(card.needs_you.is_some());
        let limited = ThreadId::new("usage-limited");
        store
            .create(&limited, quiet_thread("usage-limited"))
            .unwrap();
        let limit = open_request(RequestKind::UsageLimit, "limit-1", None);
        let card = store.append(&limited, vec![limit]).unwrap().card;
        assert!(card.needs_you.is_some());
        // A screen handoff as the host opens one (a step for the person on the agent's browser
        // tab): v1 sent approval handoffs beside the items (DecisionInbox.ts:608); GOAT 2 lists
        // the open Handoff request as an ordinary item (lane C, C5-30).
        let handed = ThreadId::new("handed-over");
        store.create(&handed, quiet_thread("handed-over")).unwrap();
        let mut handoff = open_request(RequestKind::Handoff, "ho_browser_1", None);
        if let goat2_contracts::LogEvent::RequestOpened(r) = &mut handoff {
            r.summary = "Finish sign-in".into();
            r.handoff = Some(goat2_contracts::RequestHandoff {
                target: goat2_contracts::HandoffTarget::Known(
                    goat2_contracts::HandoffTargetKnown::Browser {
                        tab_id: goat2_contracts::HandoffTargetId::parse("tab-1").unwrap(),
                    },
                ),
                title: goat2_contracts::HandoffTitle::parse("Finish a step in Sign in").unwrap(),
                location: goat2_contracts::HandoffLocation::parse("The agent's browser tab")
                    .unwrap(),
            });
        }
        let card = store.append(&handed, vec![handoff]).unwrap().card;
        assert!(card.needs_you.is_some());
        store
            .create(&ThreadId::new("idle"), quiet_thread("idle"))
            .unwrap();
        store.flush().unwrap();
    }
    let (store, report) = LaneAStore::open(&path).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let held = store.card(&ThreadId::new("resend-held")).unwrap();
    assert!(held.active_run_id.is_none(), "the restart settles the run");
    assert_eq!(held.open_resends, Some(1));
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let host = Host::open(options(path, 2), Arc::new(store), Arc::new(fake), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    let rx = host.watch_inbox().unwrap();
    let mut listed: Vec<(String, Option<RequestKind>)> = rx
        .borrow()
        .as_ref()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i.dock.as_ref().unwrap().thread_id.to_string(),
                i.kind.clone(),
            )
        })
        .collect();
    listed.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        listed,
        [
            ("handed-over".to_owned(), Some(RequestKind::Handoff)),
            ("resend-held".to_owned(), Some(RequestKind::Resend)),
            ("usage-limited".to_owned(), Some(RequestKind::UsageLimit)),
        ]
    );
    let handoff = rx
        .borrow()
        .as_ref()
        .unwrap()
        .iter()
        .find(|i| i.kind == Some(RequestKind::Handoff))
        .map(|i| (i.title.clone(), i.counted))
        .unwrap();
    assert_eq!(handoff, ("Finish sign-in".to_owned(), true));
    host.shutdown().await;
}

/// A host that starts with an open item serves it from the first moment: the list is computed
/// before the host serves anyone.
#[tokio::test]
async fn the_first_list_is_there_when_the_host_starts() {
    let t = setup().await;
    let id = bot(&t);
    say(&t, &id, "s-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    t.host
        .mcp()
        .request_ask(&me, decision_args("Still open?"))
        .await;
    let t = reopen(t).await;
    let rx = t.host.watch_inbox().unwrap();
    let titles: Vec<String> = rx
        .borrow()
        .as_ref()
        .unwrap()
        .iter()
        .map(|i| i.title.clone())
        .collect();
    assert_eq!(titles, ["Still open?"]);
}

/// The first value is the inbox as the host computes it; a card change that opens an item and a
/// routing change (an escalation, no card change) each publish exactly one new list.
#[tokio::test]
async fn the_feed_publishes_the_inbox_and_one_list_per_change() {
    let t = setup().await;
    let mut rx = t.host.watch_inbox().expect("the host serves the inbox");
    assert_eq!(
        **rx.borrow_and_update().as_ref().unwrap(),
        decisions::inbox(&t.host).unwrap().items
    );
    let id = bot(&t);
    say(&t, &id, "f-1", "plan the release").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    settled_recomputes(&t).await;
    assert_eq!(lists_since(&mut rx), 0);

    // A card change: the bot's own ask.
    assert!(matches!(
        t.host.mcp().request_ask(&me, decision_args("Mine?")).await,
        SurfaceResult::NeedsHuman { .. }
    ));
    let items = next(&mut rx).await;
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].title, "Mine?");
    assert_eq!(*items, decisions::inbox(&t.host).unwrap().items);
    assert_eq!(no_more_lists(&t, &mut rx).await, 0, "one change, one list");

    // A routing change: a worker's decision goes to the bot first; the bot escalates it.
    let worker = start_worker(&t, &me, "Prepare it").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    assert!(matches!(
        t.host
            .mcp()
            .request_ask(&wme, decision_args("Ship today?"))
            .await,
        SurfaceResult::NeedsHuman { .. }
    ));
    let routed = |items: &InboxItems| {
        items
            .iter()
            .find(|i| i.title == "Ship today?")
            .and_then(|i| i.routed_to)
    };
    let start = Instant::now();
    while routed(rx.borrow_and_update().as_ref().unwrap())
        != Some(goat2_contracts::DecisionRoute::Parent)
    {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "never routed to the bot"
        );
        let _ = tokio::time::timeout(Duration::from_millis(100), rx.changed()).await;
    }
    settled_recomputes(&t).await;
    rx.borrow_and_update();
    let item_id = rx
        .borrow()
        .as_ref()
        .unwrap()
        .iter()
        .find(|i| i.title == "Ship today?")
        .unwrap()
        .id
        .clone();
    let done = t
        .host
        .mcp()
        .decision_escalate(
            &me,
            goat2_contracts::DecisionEscalateInput {
                id: item_id,
                reason: "Needs the person".into(),
            },
        )
        .await;
    assert!(matches!(done, SurfaceResult::Ok { .. }), "{done:?}");
    let items = next(&mut rx).await;
    assert_eq!(routed(&items), Some(goat2_contracts::DecisionRoute::Person));
    assert_eq!(*items, decisions::inbox(&t.host).unwrap().items);
    assert_eq!(no_more_lists(&t, &mut rx).await, 0, "one change, one list");
}

/// Card churn from a streaming run (appliedSeq, timestamps) recomputes nothing; a change of an
/// inbox field (the run ends) recomputes, and an unchanged list is not published.
#[tokio::test]
async fn card_changes_outside_the_inbox_fields_do_not_recompute() {
    let t = setup().await;
    let mut rx = t.host.watch_inbox().unwrap();
    let id = bot(&t);
    say(&t, &id, "n-1", "work").await;
    eventually("running", || running(&t, &id)).await;
    eventually("the store shows the run", || {
        t.host
            .store()
            .card(&id)
            .is_some_and(|c| c.active_run_id.is_some())
    })
    .await;
    let before = settled_recomputes(&t).await;
    rx.borrow_and_update();
    let applied = |t: &T| t.host.store().card(&id).map_or(0, |c| c.applied_seq);
    let applied_before = applied(&t);
    let turn_id = t.fake.active_turn(&id).unwrap();
    for n in 0..10 {
        let item = assistant_item(&id, &ItemId::new(format!("a-{n}")), &turn_id, "streaming");
        assert!(t.fake.emit(
            &id,
            EngineEvent::ItemCompleted {
                turn_id: turn_id.clone(),
                item: Box::new(item),
                locator: None,
            },
        ));
    }
    // The card did move (ten lines of the run applied). The store announces a card only when a
    // card field changes (core::card_forward relays its channel), so this churn may reach no
    // card subscriber at all; either way it must not recompute the inbox.
    eventually("the run's lines applied", || {
        applied(&t) >= applied_before + 10
    })
    .await;
    assert_eq!(
        settled_recomputes(&t).await,
        before,
        "streaming churn recomputed the inbox"
    );

    // The run ends: status and active run change, so the inbox is recomputed; it is still
    // empty, so nothing is published.
    t.fake.finish_turn(&id, "Done.");
    eventually("the store shows the run ended", || {
        t.host
            .store()
            .card(&id)
            .is_some_and(|c| c.active_run_id.is_none())
    })
    .await;
    let after = settled_recomputes(&t).await;
    assert!(after > before, "the run's end did not recompute");
    assert_eq!(lists_since(&mut rx), 0, "an unchanged list was published");
}

/// Review r1 P1: a worker's item routed to its bot while the bot's wake waits in its queue goes to
/// the person when that wake is cancelled, though the bot keeps running (no card field the feed
/// compares changes): the input.changed line pokes the feed.
#[tokio::test]
async fn a_cancelled_parent_wake_routes_the_item_to_the_person() {
    let t = setup().await;
    let mut rx = t.host.watch_inbox().unwrap();
    let id = bot(&t);
    say(&t, &id, "w-1", "plan").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Prepare it").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    t.host
        .mcp()
        .request_ask(&wme, decision_args("Ship today?"))
        .await;
    let routed = |items: &InboxItems| items.first().and_then(|i| i.routed_to);
    eventually("routed to the bot", || {
        routed(rx.borrow().as_ref().unwrap()) == Some(goat2_contracts::DecisionRoute::Parent)
    })
    .await;
    let wake = t
        .host
        .store()
        .fold(&id)
        .unwrap()
        .queued_inputs
        .into_iter()
        .find(|q| q.text.contains("asked you to decide"))
        .expect("the wake waits behind the bot's running turn")
        .input_id;
    settled_recomputes(&t).await;
    rx.borrow_and_update();
    let card_before = t.host.store().card(&id).unwrap();
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "cancel_queued", "reqId": "r", "clientRequestId": "cancel-wake",
        "threadId": id, "inputId": wake,
    }))
    .unwrap();
    t.host.command(frame).await.unwrap();
    let card_after = t.host.store().card(&id).unwrap();
    assert_eq!(
        (card_before.status, card_before.active_run_id),
        (card_after.status, card_after.active_run_id),
        "the bot keeps running"
    );
    let items = next(&mut rx).await;
    assert_eq!(routed(&items), Some(goat2_contracts::DecisionRoute::Person));
    assert!(items[0].counted);
    assert_eq!(*items, decisions::inbox(&t.host).unwrap().items);
}

/// Review r1 P2: a usage limit that closes while a later ask stays open leaves the card's
/// counts, needsYou and needsYouAt as they were; the request.resolved line pokes the feed and the
/// limit leaves the list.
#[tokio::test]
async fn a_usage_limit_closing_under_a_later_ask_leaves_the_list() {
    use goat2_contracts::RequestKind;
    let t = setup().await;
    let mut rx = t.host.watch_inbox().unwrap();
    let id = bot(&t);
    say(&t, &id, "u-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let turn_id = t.fake.active_turn(&id).unwrap();
    assert!(t.fake.emit(
        &id,
        EngineEvent::RequestOpened {
            turn_id,
            key: "limit-1".into(),
            item_id: None,
            kind: RequestKind::UsageLimit,
            summary: "Usage limit reached".into(),
            item: None,
        },
    ));
    eventually("the limit is listed", || {
        rx.borrow().as_ref().unwrap().len() == 1
    })
    .await;
    t.host.mcp().request_ask(&me, decision_args("Mine?")).await;
    eventually("both listed", || rx.borrow().as_ref().unwrap().len() == 2).await;
    settled_recomputes(&t).await;
    rx.borrow_and_update();
    let card_before = t.host.store().card(&id).unwrap();
    assert!(t.fake.emit(
        &id,
        EngineEvent::RequestClosed {
            key: "limit-1".into()
        }
    ));
    let items = next(&mut rx).await;
    let card_after = t.host.store().card(&id).unwrap();
    assert_eq!(
        (
            card_before.open_asks,
            card_before.needs_you,
            card_before.needs_you_at,
            card_before.status
        ),
        (
            card_after.open_asks,
            card_after.needs_you,
            card_after.needs_you_at,
            card_after.status
        ),
        "the card shows nothing of the closed limit"
    );
    let kinds: Vec<_> = items.iter().map(|i| i.kind.clone()).collect();
    assert_eq!(kinds, [Some(RequestKind::Decision)]);
}

/// Review r2 P2: a request whose waiting item is completed in a later append (the item id named,
/// no item inline) gets its questions in the list once the item lands: item.completed of a
/// user_input_request pokes the feed.
#[tokio::test]
async fn a_request_item_completed_after_its_request_updates_the_list() {
    let t = setup().await;
    let mut rx = t.host.watch_inbox().unwrap();
    let id = bot(&t);
    say(&t, &id, "i-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let turn_id = t.fake.active_turn(&id).unwrap();
    assert!(t.fake.emit(
        &id,
        EngineEvent::RequestOpened {
            turn_id: turn_id.clone(),
            key: "q-key".into(),
            item_id: Some(ItemId::new("q-1")),
            kind: goat2_contracts::RequestKind::Question,
            summary: "Which way?".into(),
            item: None,
        },
    ));
    eventually("listed", || rx.borrow().as_ref().unwrap().len() == 1).await;
    settled_recomputes(&t).await;
    let questions = |items: &InboxItems| {
        items[0]
            .pending
            .as_ref()
            .map(|p| p.questions.len())
            .unwrap_or_default()
    };
    assert_eq!(questions(rx.borrow_and_update().as_ref().unwrap()), 0);
    let request_id = t.host.store().fold(&id).unwrap().open_requests[0]
        .request_id
        .clone();
    let mut item = assistant_item(&id, &ItemId::new("q-1"), &turn_id, "");
    item.body = goat2_contracts::TurnItemBody::UserInputRequest {
        restart_message_eligible: None,
        request_id,
        questions: vec![goat2_contracts::UserInputQuestion {
            id: "way".into(),
            header: "Way".into(),
            question: "Left or right?".into(),
            options: ["Left", "Right"]
                .iter()
                .map(|l| goat2_contracts::UserInputOption {
                    label: (*l).into(),
                    description: String::new(),
                    value: None,
                    preview: None,
                })
                .collect(),
            multi_select: None,
            allow_custom_answer: None,
            initial_answer: None,
            required: None,
        }],
    };
    assert!(t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id,
            item: Box::new(item),
            locator: None,
        },
    ));
    let items = next(&mut rx).await;
    assert_eq!(questions(&items), 1);
    assert_eq!(*items, decisions::inbox(&t.host).unwrap().items);
}

/// Lane E's attention feed through the real host: a bot's own question writes an attention event
/// (P2-E's alerts), which wakes the feed and is served as the first page after sequence 0.
#[tokio::test]
async fn the_attention_feed_serves_a_bots_question() {
    let t = setup().await;
    let mut rx = t.host.watch_attention();
    let id = bot(&t);
    say(&t, &id, "a-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let SurfaceResult::NeedsHuman { handoff, .. } = t
        .host
        .mcp()
        .request_ask(&me, decision_args("Ship it?"))
        .await
    else {
        panic!("no ask")
    };
    tokio::time::timeout(Duration::from_secs(5), rx.changed())
        .await
        .expect("no attention wake")
        .unwrap();
    let newest = *rx.borrow_and_update();
    let host = t.host.clone();
    let page = tokio::task::spawn_blocking(move || host.attention_after(0))
        .await
        .unwrap()
        .unwrap()
        .events;
    let event = page
        .iter()
        .find(|e| e.request_id.as_ref().map(|r| r.as_str()) == Some(handoff.handoff_id.as_str()))
        .expect("the question's event");
    assert_eq!(event.kind, goat2_contracts::ChannelAttentionKind::Question);
    assert_eq!(page.last().unwrap().sequence, newest);
    let host = t.host.clone();
    assert!(
        tokio::task::spawn_blocking(move || host.attention_after(newest))
            .await
            .unwrap()
            .unwrap()
            .events
            .is_empty()
    );
}

/// C5-21: the feed's copy of an item is clamped to the wire bounds (a label cut, an option whose
/// id is too long left out, truncated set) while the stored request keeps everything: the bot
/// answers with the option the clamp left out, and that answer is taken.
#[tokio::test]
async fn inbox_items_are_clamped_on_the_wire_and_answered_against_the_stored_request() {
    let t = setup().await;
    let mut rx = t.host.watch_inbox().unwrap();
    let id = bot(&t);
    say(&t, &id, "c-1", "plan").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Prepare it").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    let long_id = "o".repeat(goat2_contracts::limits::DECISION_ID_MAX_CHARS + 10);
    let long_label = "L".repeat(goat2_contracts::limits::DECISION_LABEL_MAX_CHARS + 50);
    let mut args = decision_args("Which one?");
    args.options = vec![
        goat2_contracts::DecisionOption {
            id: "a".into(),
            label: long_label.clone(),
            consequence: "A it is".into(),
        },
        goat2_contracts::DecisionOption {
            id: long_id.clone(),
            label: "Long".into(),
            consequence: "Long it is".into(),
        },
    ];
    let asked = t.host.mcp().request_ask(&wme, args).await;
    assert!(
        matches!(asked, SurfaceResult::NeedsHuman { .. }),
        "{asked:?}"
    );
    let item = loop {
        if let Some(item) = rx
            .borrow_and_update()
            .as_ref()
            .unwrap()
            .iter()
            .find(|i| i.title == "Which one?")
        {
            break item.clone();
        }
        tokio::time::timeout(Duration::from_secs(30), rx.changed())
            .await
            .expect("the item never listed")
            .unwrap();
    };
    assert!(item.truncated);
    let ids: Vec<&str> = item.options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(
        ids,
        ["a"],
        "the option with a too long id is left out of the wire copy"
    );
    assert!(
        item.options[0].label.chars().count() <= goat2_contracts::limits::DECISION_LABEL_MAX_CHARS
    );
    let stored = t.host.store().fold(&worker).unwrap().open_requests;
    let options = stored[0].options.as_ref().unwrap();
    assert!(options.iter().any(|o| o.id == long_id) && options[0].label == long_label);
    let answered = t
        .host
        .mcp()
        .decision_answer(
            &me,
            goat2_contracts::DecisionAnswerInput {
                id: item.id.clone(),
                host: None,
                text: None,
                option_id: Some(long_id.clone()),
                answers: None,
                decision: None,
                reason: "the long one".into(),
            },
        )
        .await;
    assert!(matches!(answered, SurfaceResult::Ok { .. }), "{answered:?}");
    eventually("answered", || {
        t.host
            .store()
            .fold(&worker)
            .unwrap()
            .open_requests
            .is_empty()
    })
    .await;
}

/// A burst of changes during a recompute costs one more recompute, never one per change: with
/// the feed's recompute parked (its hold), one rename starts a recompute, nineteen more arrive
/// while it is held, and after it is released exactly one follow-up runs (the changes coalesced
/// into it) and the last list carries the last title. Milestones only: the recompute's start,
/// the feed taking in every renamed card, the feed settling.
#[tokio::test]
async fn a_burst_of_changes_is_coalesced() {
    let t = setup().await;
    let mut rx = t.host.watch_inbox().unwrap();
    let id = bot(&t);
    say(&t, &id, "c-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    t.host.mcp().request_ask(&me, decision_args("Mine?")).await;
    eventually("listed", || rx.borrow().as_ref().unwrap().len() == 1).await;
    let before = settled_recomputes(&t).await;
    rx.borrow_and_update();
    let rename = |n: usize| {
        serde_json::from_value::<ClientFrame>(serde_json::json!({
            "type": "rename_thread", "reqId": "r", "clientRequestId": format!("rn-{n}"),
            "threadId": id, "title": format!("Title {n}"),
        }))
        .unwrap()
    };
    let feed = t.host.inbox_feed();
    let started = feed.recomputes_started();
    let held = feed.hold_recomputes().await;
    t.host.command(rename(0)).await.unwrap();
    eventually("a recompute started and parked", || {
        feed.recomputes_started() > started
    })
    .await;
    for n in 1..20 {
        t.host.command(rename(n)).await.unwrap();
    }
    let newest = t.host.store().card(&id).unwrap().card_seq;
    eventually("the feed took in every renamed card", || {
        feed.card_seq_seen() >= newest
    })
    .await;
    assert_eq!(
        t.host.inbox_recomputes(),
        before,
        "the parked recompute finished"
    );
    // One recompute at a time: the changes are owed to one follow-up, whose window opens only
    // once the parked recompute is done.
    assert_eq!(
        feed.owed(),
        (true, false),
        "a second recompute was set up while one ran"
    );
    assert_eq!(feed.recomputes_started(), started + 1);
    drop(held);
    let recomputes = settled_recomputes(&t).await - before;
    assert_eq!(
        recomputes, 2,
        "20 changes: the parked recompute and one follow-up"
    );
    assert!(
        rx.has_changed().unwrap(),
        "the renamed title was not published"
    );
    let title = rx.borrow_and_update().as_ref().unwrap()[0]
        .from
        .thread_title
        .clone();
    assert_eq!(title.as_deref(), Some("Title 19"));
}

/// Cost of one inbox read on a store with 2,000 cards and 50 open requests (lane E asked for it;
/// over ~50 ms means asking P2-E for an incremental inbox). Run:
/// `cargo test -p goat2-host --test inbox_feed -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement, not a check"]
async fn inbox_cost_with_2000_cards_and_50_open_requests() {
    use goat2_contracts::{
        EngineConfig, FollowUpMode, LogEvent, NotifyKind, RequestId, RequestKind, RequestOpened,
        RequestOrigin, ThreadCreated, ThreadKind, UserNotified,
    };
    use goat2_host::store::ThreadStore;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    {
        let (store, _) = LaneAStore::open(&path).unwrap();
        let created = |n: usize| ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: format!("thread {n}"),
            project_id: None,
            bot_id: None,
            parent: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "m".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: "/tmp".into(),
            },
            follow_up_mode: FollowUpMode::Steer,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            bot_work_kind: None,
            google_workspace_connectors: None,
        };
        let context = "c".repeat(500);
        std::thread::scope(|scope| {
            for part in 0..16 {
                let store = &store;
                let context = &context;
                scope.spawn(move || {
                    for n in (part..2000).step_by(16) {
                        let id = ThreadId::new(format!("t{n:04}"));
                        store.create(&id, created(n)).unwrap();
                        if n % 40 != 0 {
                            continue;
                        }
                        // 50 threads with a 200-line log and one open agent ask.
                        let lines: Vec<LogEvent> = (0..200)
                            .map(|i| {
                                LogEvent::UserNotified(UserNotified {
                                    work: None,
                                    stall: None,
                                    webhook: None,
                                    run_id: None,
                                    kind: NotifyKind::Result,
                                    text: format!("line {i} {}", "x".repeat(200)),
                                    source: None,
                                })
                            })
                            .collect();
                        store.append(&id, lines).unwrap();
                        store
                            .append(
                                &id,
                                vec![LogEvent::RequestOpened(RequestOpened {
                                    response_mode: None,
                                    restart_questions: None,
                                    resumed_after_restart: None,
                                    computer_use_app: None,
                                    opened_at: None,
                                    request_id: RequestId::new(format!("ask-{n}")),
                                    run_id: None,
                                    item_id: None,
                                    kind: RequestKind::Decision,
                                    summary: format!("Decide {n}?"),
                                    context: Some(context.clone()),
                                    options: None,
                                    recommended: None,
                                    item: None,
                                    origin: Some(RequestOrigin::Agent),
                                    expires_at: None,
                                    secret: None,
                                    handoff: None,
                                    code_cell_approval: None,
                                })],
                            )
                            .unwrap();
                    }
                });
            }
        });
        store.flush().unwrap();
    }
    // Reopened, so the read starts from what a restarted host has in memory.
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let host = Host::open(options(path, 1), Arc::new(store), Arc::new(fake), stall).unwrap();
    assert_eq!(host.store().cards().len(), 2000);
    let mut times = Vec::new();
    for _ in 0..11 {
        let h = host.clone();
        let (ms, n) = tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            let items = decisions::inbox(&h).unwrap().items;
            (start.elapsed().as_secs_f64() * 1000.0, items.len())
        })
        .await
        .unwrap();
        assert_eq!(n, 50);
        times.push(ms);
    }
    let first = times.remove(0);
    times.sort_by(f64::total_cmp);
    // Where the time goes: the card list, every card's fold, the asking threads' logs.
    let store = host.store().clone();
    let (cards_ms, folds_ms, logs_ms) = tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let cards = store.cards();
        let cards_ms = start.elapsed().as_secs_f64() * 1000.0;
        let start = Instant::now();
        let asking: Vec<ThreadId> = cards
            .iter()
            .filter(|c| {
                store
                    .fold(&c.id)
                    .is_some_and(|f| !f.open_requests.is_empty())
            })
            .map(|c| c.id.clone())
            .collect();
        let folds_ms = start.elapsed().as_secs_f64() * 1000.0;
        let start = Instant::now();
        for id in &asking {
            store.read_after(id, 0).unwrap();
        }
        (cards_ms, folds_ms, start.elapsed().as_secs_f64() * 1000.0)
    })
    .await
    .unwrap();
    println!(
        "inbox() over 2000 cards / 50 open requests: first {first:.1} ms, then median {:.1} ms, max {:.1} ms \
         (cards() {cards_ms:.1} ms, 2000 folds {folds_ms:.1} ms, 50 logs {logs_ms:.1} ms)",
        times[times.len() / 2],
        times[times.len() - 1]
    );
}

/// expiresAt of an ask three seconds from now: time for the ask to open and list on a loaded
/// machine before it expires.
fn soon() -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(3))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Until `at` (an ask's expiresAt) has passed on the wall clock.
async fn until_past(at: &str) {
    let at = chrono::DateTime::parse_from_rfc3339(at).unwrap();
    while chrono::Utc::now() <= at {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// v1 parity (DecisionInbox.ts:586: feedSnapshot runs expire() first, and runDueWork closes due
/// items): an agent's ask past its expiresAt leaves the inbox feed. The host's expiry timer
/// (bot/expiry.rs) closes it as expired, which changes the card and wakes the feed, with no other
/// change.
#[tokio::test]
async fn an_expired_ask_leaves_the_feed_when_the_timer_closes_it() {
    let t = setup_with(|o| o.bot_guards.expiry_tick = Duration::from_millis(100)).await;
    let mut rx = t.host.watch_inbox().expect("the host serves the inbox");
    let id = bot(&t);
    say(&t, &id, "x-1", "plan the release").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    // The ask has to be listed before it expires to show the timer taking it out: on a host
    // too slow for that (the read filter already left it out), ask again with a new expiry.
    // Its expiry is real time: the actor closes an ask as expired only once its expiresAt has
    // passed on the host's clock (nobody expires an ask early), so no test hook can advance it.
    let mut title = None;
    let mut attempts = 0;
    for attempt in 0..5 {
        attempts = attempt + 1;
        let summary = format!("Before noon? {attempt}");
        let at = soon();
        let mut ask = decision_args(&summary);
        ask.expires_at = Some(at.clone());
        if !matches!(
            t.host.mcp().request_ask(&me, ask).await,
            SurfaceResult::NeedsHuman { .. }
        ) {
            continue;
        }
        let expires = chrono::DateTime::parse_from_rfc3339(&at).unwrap();
        let listed = loop {
            // The clock first: a list seen before this moment was taken before the expiry.
            let now = chrono::Utc::now();
            let listed = rx
                .borrow_and_update()
                .as_ref()
                .unwrap()
                .iter()
                .any(|i| i.title == summary);
            if now >= expires {
                break false;
            }
            if listed {
                break true;
            }
            let _ = tokio::time::timeout(Duration::from_millis(200), rx.changed()).await;
        };
        if listed {
            title = Some(summary);
            break;
        }
        // This ask expired before it was seen listed: let the timer close it and the feed take
        // that in before the next try, so it cannot be what the next try sees change.
        eventually("the missed ask is closed", || {
            !t.host
                .store()
                .fold(&id)
                .unwrap()
                .open_requests
                .iter()
                .any(|r| r.summary == summary)
        })
        .await;
        settled_recomputes(&t).await;
        rx.borrow_and_update();
    }
    let title = title.expect("no ask was listed before it expired in 5 tries");
    println!("an ask was listed before its expiry on attempt {attempts} of 5");
    let items = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            rx.changed().await.unwrap();
            let items = rx.borrow_and_update().as_ref().unwrap().clone();
            if !items.iter().any(|i| i.title == title) {
                return items;
            }
        }
    })
    .await
    .expect("the expired ask never left the feed");
    assert_eq!(*items, decisions::inbox(&t.host).unwrap().items);
    let closed = t
        .host
        .store()
        .fold(&id)
        .unwrap()
        .open_requests
        .iter()
        .any(|r| r.summary == title);
    assert!(!closed, "the timer closed the ask");
}

/// The same with the expiry timer stalled: the inbox read itself leaves an expired ask out
/// (decisions::project drops an agent ask past its expiresAt on every read), so the next list the
/// feed computes for any other change no longer has it, though the ask is still open.
#[tokio::test]
async fn an_expired_ask_is_left_out_of_the_next_list_before_the_timer_closes_it() {
    let t = setup_with(|o| o.bot_guards.expiry_tick = Duration::from_secs(3600)).await;
    let mut rx = t.host.watch_inbox().expect("the host serves the inbox");
    let id = bot(&t);
    say(&t, &id, "x-1", "plan the release").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let at = soon();
    let mut ask = decision_args("Before noon?");
    ask.expires_at = Some(at.clone());
    assert!(matches!(
        t.host.mcp().request_ask(&me, ask).await,
        SurfaceResult::NeedsHuman { .. }
    ));
    until_past(&at).await;
    settled_recomputes(&t).await;
    rx.borrow_and_update();

    // Another change recomputes the list.
    assert!(matches!(
        t.host
            .mcp()
            .request_ask(&me, decision_args("After lunch?"))
            .await,
        SurfaceResult::NeedsHuman { .. }
    ));
    let items = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            rx.changed().await.unwrap();
            let items = rx.borrow_and_update().as_ref().unwrap().clone();
            if items.iter().any(|i| i.title == "After lunch?") {
                return items;
            }
        }
    })
    .await
    .expect("the second ask never listed");
    let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, ["After lunch?"], "the expired ask is left out");
    let still_open = t
        .host
        .store()
        .fold(&id)
        .unwrap()
        .open_requests
        .iter()
        .any(|r| r.summary == "Before noon?");
    assert!(still_open, "the stalled timer has not closed it");
}

/// A question card's ask: listing it reads the thread's log (its questions are in the card).
fn question_args(summary: &str) -> goat2_host::api::RequestAskArgs {
    goat2_host::api::RequestAskArgs {
        kind: goat2_host::api::AskKind::Question,
        summary: summary.into(),
        detail: None,
        options: Vec::new(),
        recommended: None,
        questions: vec![goat2_contracts::UserInputQuestion {
            id: "branch".into(),
            header: "Branch".into(),
            question: "Which branch?".into(),
            options: ["main", "dev"]
                .iter()
                .map(|l| goat2_contracts::UserInputOption {
                    label: (*l).into(),
                    description: String::new(),
                    value: None,
                    preview: None,
                })
                .collect(),
            multi_select: None,
            allow_custom_answer: None,
            initial_answer: None,
            required: None,
        }],
        expires_at: None,
        non_blocking: None,
        client_request_id: None,
    }
}

/// The log file of thread `id` under the data folder.
fn log_of(dir: &std::path::Path, id: &ThreadId) -> std::path::PathBuf {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, &mut files);
    files
        .into_iter()
        .find(|p| p.ends_with("goat.jsonl") && p.to_string_lossy().contains(id.as_str()))
        .expect("the thread's log")
}

/// Makes a file unreadable (mode 000) and back.
#[cfg(unix)]
fn readable(path: &std::path::Path, yes: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if yes { 0o644 } else { 0o000 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Until the feed has read and failed more than `count` times.
#[cfg(unix)]
async fn failed_past(t: &T, count: u64) -> u64 {
    let start = Instant::now();
    loop {
        let failed = t.host.inbox_feed().failed_reads();
        if failed > count {
            return failed;
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the feed did not read again"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// C5-30 / v1 DecisionFeed.ts:120-136: a first inbox read that fails (a log the host cannot
/// read at start) is published as the failure, never as an empty inbox; the feed reads again on
/// its own (no change needed) and publishes the list once the log is readable.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_first_read_is_a_failure_not_an_empty_inbox_and_heals() {
    let t = setup().await;
    let id = bot(&t);
    say(&t, &id, "e-1", "ask me").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(matches!(
        t.host
            .mcp()
            .request_ask(&me, question_args("Which branch?"))
            .await,
        SurfaceResult::NeedsHuman { .. }
    ));
    let rx = t.host.watch_inbox().unwrap();
    eventually("listed", || {
        rx.borrow()
            .as_ref()
            .is_ok_and(|items| items.iter().any(|i| i.title == "Which branch?"))
    })
    .await;
    let log = log_of(t._dir.path(), &id);
    let t = reopen_with(t, |_| readable(&log, false)).await;
    let mut rx = t.host.watch_inbox().unwrap();
    let first = rx.borrow_and_update().clone();
    assert!(first.is_err(), "the first read failed: {first:?}");
    let failed = t.host.inbox_feed().failed_reads();
    assert!(failed >= 1);
    // It reads again by itself and keeps failing quietly (the same failure is not published again).
    failed_past(&t, failed).await;
    assert!(
        !rx.has_changed().unwrap(),
        "the same failure published again"
    );
    readable(&log, true);
    let healed = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            rx.changed().await.unwrap();
            let state = rx.borrow_and_update().clone();
            if let Ok(items) = state {
                return items;
            }
        }
    })
    .await
    .expect("the feed never read the inbox again");
    assert!(
        healed.iter().any(|i| i.title == "Which branch?"),
        "{healed:?}"
    );
    assert_eq!(*healed, decisions::inbox(&t.host).unwrap().items);
}

/// A later read that fails replaces the list with the failure once; the feed retries (0.5 s,
/// 1 s, ...) without publishing it again, and the next list it reads goes out.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_later_read_publishes_the_failure_once_then_the_next_list() {
    let t = setup().await;
    let mut rx = t.host.watch_inbox().unwrap();
    let id = bot(&t);
    say(&t, &id, "e-1", "ask me").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(matches!(
        t.host
            .mcp()
            .request_ask(&me, question_args("Which branch?"))
            .await,
        SurfaceResult::NeedsHuman { .. }
    ));
    eventually("listed", || {
        rx.borrow()
            .as_ref()
            .is_ok_and(|items| items.iter().any(|i| i.title == "Which branch?"))
    })
    .await;
    settled_recomputes(&t).await;
    rx.borrow_and_update();
    let log = log_of(t._dir.path(), &id);
    readable(&log, false);
    let failed = t.host.inbox_feed().failed_reads();

    // A change elsewhere recomputes the list, and the read fails.
    let limited = ThreadId::new("usage-limited");
    t.host
        .store()
        .create(&limited, quiet_thread("usage-limited"))
        .unwrap();
    let limit = open_request(goat2_contracts::RequestKind::UsageLimit, "limit-1", None);
    t.host.store().append(&limited, vec![limit]).unwrap();
    tokio::time::timeout(Duration::from_secs(30), rx.changed())
        .await
        .expect("the failure was not published")
        .unwrap();
    assert!(rx.borrow_and_update().is_err());
    // Two more reads fail on their own; nothing more is published.
    let failed = failed_past(&t, failed).await;
    failed_past(&t, failed).await;
    assert!(
        !rx.has_changed().unwrap(),
        "the same failure published again"
    );

    readable(&log, true);
    let items = tokio::time::timeout(Duration::from_secs(30), async {
        rx.changed().await.unwrap();
        rx.borrow_and_update().clone()
    })
    .await
    .expect("the feed never read the inbox again")
    .expect("the next read is a list");
    let mut titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
    titles.sort_unstable();
    assert_eq!(titles, ["Which branch?", "limit-1?"]);
}

/// C5-31 through the real host: two threads whose logs were replaced outside the store (the store
/// holds them damaged until a restart) are named in the next list, sorted, with their total;
/// their items are left out and the list is still published.
#[tokio::test]
async fn damaged_threads_are_named_in_the_published_list() {
    let t = setup().await;
    let mut rx = t.host.watch_inbox().unwrap();
    let id = bot(&t);
    say(&t, &id, "u-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Do it").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    assert!(matches!(
        t.host.mcp().request_ask(&me, question_args("Bot's?")).await,
        SurfaceResult::NeedsHuman { .. }
    ));
    assert!(matches!(
        t.host
            .mcp()
            .request_ask(&wme, question_args("Worker's?"))
            .await,
        SurfaceResult::NeedsHuman { .. }
    ));
    eventually("both listed", || {
        rx.borrow().as_ref().is_ok_and(|list| list.len() == 2)
    })
    .await;
    for thread in [&id, &worker] {
        std::fs::write(log_of(t._dir.path(), thread), b"").unwrap();
    }
    // A change elsewhere recomputes the list.
    let limited = ThreadId::new("usage-limited");
    t.host
        .store()
        .create(&limited, quiet_thread("usage-limited"))
        .unwrap();
    let limit = open_request(goat2_contracts::RequestKind::UsageLimit, "limit-1", None);
    t.host.store().append(&limited, vec![limit]).unwrap();
    let list = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            rx.changed().await.unwrap();
            let state = rx.borrow_and_update().clone();
            if let Ok(list) = state
                && list.unreadable.is_some()
            {
                return list;
            }
        }
    })
    .await
    .expect("the damaged threads were never named");
    let mut ids = vec![id.clone(), worker.clone()];
    ids.sort();
    assert_eq!(
        list.unreadable,
        Some(goat2_contracts::InboxUnreadable {
            thread_ids: ids,
            total: 2
        })
    );
    let titles: Vec<&str> = list.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(
        titles,
        ["limit-1?"],
        "the damaged threads' items are left out"
    );
}
