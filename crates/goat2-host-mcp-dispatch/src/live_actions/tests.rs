use super::*;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use std::sync::atomic::{AtomicBool, Ordering};

fn fresh() -> Id {
    super::fresh().unwrap()
}
fn input(text: &str) -> Input {
    super::input(text).unwrap()
}

async fn bridge(dir: &std::path::Path) -> (Bridge, LivePrincipal, Id) {
    with_engine(dir, FakeEngine::new(FakeScript::default())).await
}

async fn with_engine(dir: &std::path::Path, fake: FakeEngine) -> (Bridge, LivePrincipal, Id) {
    let (store, _) = LaneAStore::open(dir).unwrap();
    let mut options = HostOptions::new(dir.into(), 1, "test".into(), dir.display().to_string());
    options.bot_runtime = Some(goat2_host_bot::BotService::FACTORY);
    let host = Host::open(
        options,
        Arc::new(store),
        Arc::new(fake),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let cmd = serde_json::from_value(serde_json::json!({
        "type":"start_thread","reqId":"r","clientRequestId":"c","kind":"user","title":"Example",
        "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access","cwd":dir
    }))
    .unwrap();
    let thread = host.command(cmd).await.unwrap().thread_id.unwrap();
    let p = LivePrincipal {
        subject: Id::new("local:owner").unwrap(),
        session: fresh(),
        connection: Id::new(format!("conn:{}", Uuid::new_v4())).unwrap(),
        epoch: Id::new("1").unwrap(),
    };
    (
        Bridge::new(host),
        p,
        Id::new(format!("thread:{}", thread.as_str())).unwrap(),
    )
}

#[test]
fn urgency_and_digest_boundaries() {
    use notices::priority;
    assert!(priority(State::NeedsInput) < priority(State::Failed));
    assert!(priority(State::Failed) < priority(State::Succeeded));
    assert!(priority(State::Succeeded) < priority(State::Running));
    assert_ne!(
        receipts::digest(&["a", "bc"]),
        receipts::digest(&["ab", "c"])
    );
}

#[tokio::test]
async fn live_authority_revokes_queued_work_and_proposals() {
    let dir = tempfile::tempdir().unwrap();
    let (b, mut p, t) = bridge(dir.path()).await;
    p.subject = Id::new("phone:example").unwrap();
    assert_eq!(b.resolve(&p, 1, &t).await, Err(Code::NotAllowed));
    p.subject = Id::new("local:owner").unwrap();
    let alive = Arc::new(AtomicBool::new(true));
    let flag = alive.clone();
    let authority = CallerAuthority::new(move || flag.load(Ordering::Acquire));
    let s = authority.scope(b.resolve(&p, 1, &t)).await.unwrap();
    let mut sub = b.subscribe(&s).await.unwrap();
    let w = b
        .propose(&s, &fresh(), &input("thread.launch synthetic"))
        .await
        .unwrap();
    assert_eq!(w.activity, Some(Activity::ThreadDispatch));
    alive.store(false, Ordering::Release);
    assert!(
        b.decide(&s, &fresh(), w.request_id.as_ref().unwrap(), yes(&w))
            .await
            .is_err()
    );
    assert!(sub.recv().await.is_none());
    assert!(b.authorize(&s, LivePermission::Read).await.is_err());
    b.host.shutdown().await;
}

#[tokio::test]
async fn expire_decline_and_cancel_are_single_use() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, t) = bridge(dir.path()).await;
    let s = b.resolve(&p, 1, &t).await.unwrap();
    let w = b
        .propose(&s, &fresh(), &input("screen.tab observe"))
        .await
        .unwrap();
    let request = w.request_id.clone().unwrap();
    assert_eq!(w.activity, Some(Activity::Browser));
    b.with_call(&s, |c| {
        c.jobs
            .get_mut(&w.job_id)
            .unwrap()
            .pending
            .as_mut()
            .unwrap()
            .deadline = Instant::now();
        Ok(())
    })
    .unwrap();
    assert_eq!(
        b.decide(&s, &fresh(), &request, yes(&w))
            .await
            .unwrap()
            .state,
        State::Expired
    );
    assert!(b.decide(&s, &fresh(), &request, yes(&w)).await.is_err());
    let w = b
        .propose(&s, &fresh(), &input("screen.phone observe"))
        .await
        .unwrap();
    let key = fresh();
    let req = w.request_id.clone().unwrap();
    assert_eq!(
        b.decide(&s, &key, &req, LiveDecision::Decline)
            .await
            .unwrap()
            .state,
        State::Declined
    );
    assert!(b.decide(&s, &key, &req, yes(&w)).await.is_err());
    let w = b
        .propose(&s, &fresh(), &input("task.create inspect"))
        .await
        .unwrap();
    assert_eq!(
        b.cancel(&s, &fresh(), &w.job_id).await.unwrap().state,
        State::Cancelled
    );
    assert!(
        b.decide(&s, &fresh(), w.request_id.as_ref().unwrap(), yes(&w))
            .await
            .is_err()
    );
    assert!(
        b.propose(&s, &fresh(), &input("mcp.call unconfigured tool"))
            .await
            .is_err()
    );
    b.host.shutdown().await;
}

#[tokio::test]
async fn tool_delegation_cannot_claim_success_from_the_turn_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, t) = bridge(dir.path()).await;
    let s = b.resolve(&p, 1, &t).await.unwrap();
    let mut sub = b.subscribe(&s).await.unwrap();
    let w = b
        .propose(&s, &fresh(), &input("goat_describe task.create"))
        .await
        .unwrap();
    b.decide(&s, &fresh(), w.request_id.as_ref().unwrap(), yes(&w))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let LiveUpdate::Work(update) = sub.recv().await.unwrap() {
                assert_ne!(update.state, State::Succeeded);
                if update.state == State::Unknown {
                    break;
                }
            }
        }
    })
    .await
    .unwrap();
    b.disconnect(&p).await;
    b.host.shutdown().await;
}

#[tokio::test]
async fn slow_read_returns_job_and_continues_once() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, t) = bridge(dir.path()).await;
    let s = b.resolve(&p, 1, &t).await.unwrap();
    let mut job = Job::new(&s, "thread.read", Activity::ThreadRead).unwrap();
    job.transition(State::Running, "Reading");
    let w = b.with_call(&s, |c| c.insert(job)).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let bridge = b.clone();
    let scope = s.clone();
    let key = w.job_id.clone();
    let worker = tokio::spawn(async move {
        rx.await.unwrap();
        bridge.with_call(&scope, |c| {
            let j = c.jobs.get_mut(&key).unwrap();
            j.transition(State::Succeeded, "Read complete");
            let result = j.work.clone();
            c.notify();
            Ok(result)
        })
    });
    let promoted = b.fast_or_job(&s, w.clone(), worker).await.unwrap();
    assert_eq!(promoted.state, State::Running);
    assert_eq!(promoted.job_id, w.job_id);
    let mut sub = b.subscribe(&s).await.unwrap();
    tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let LiveUpdate::Work(j) = sub.recv().await.unwrap()
                && j.state == State::Succeeded
            {
                assert_eq!(j.job_id, w.job_id);
                break;
            }
        }
    })
    .await
    .unwrap();
    b.disconnect(&p).await;
    b.host.shutdown().await;
}

#[test]
fn private_inference_disallows_external_mcp_delegation() {
    let mut provider = crate::providers::ProviderInstance::default_slot("grok");
    provider.config.insert(
        crate::providers::settings::GROK_PRIVATE_INFERENCE.into(),
        "true".into(),
    );
    assert!(dispatch::private_provider(&provider));
    let mut provider = crate::providers::ProviderInstance::default_slot("claude");
    provider.environment.push("CLAUDE_CODE_USE_BEDROCK".into());
    assert!(dispatch::private_provider(&provider));
}

#[tokio::test]
async fn confirmation_is_not_transferable_or_reusable() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, t) = bridge(dir.path()).await;
    let s = b.resolve(&p, 1, &t).await.unwrap();
    let mut other = p.clone();
    other.connection = fresh();
    other.session = fresh();
    let other_scope = b.resolve(&other, 1, &t).await.unwrap();
    let proposal = b
        .propose(&s, &fresh(), &input("thread.send:queue first"))
        .await
        .unwrap();
    let request = proposal.request_id.clone().unwrap();
    assert!(
        b.decide(&other_scope, &fresh(), &request, yes(&proposal))
            .await
            .is_err()
    );
    let (a_key, c_key) = (fresh(), fresh());
    let (a, c) = tokio::join!(
        b.decide(&s, &a_key, &request, yes(&proposal)),
        b.decide(&s, &c_key, &request, yes(&proposal))
    );
    assert_ne!(a.is_ok(), c.is_ok());
    assert_eq!(
        b.host
            .store()
            .read_after(&ThreadId::new(s.target.as_str()), 0)
            .unwrap()
            .iter()
            .filter(|l| matches!(l.event, goat2_contracts::LogEvent::InputAccepted(_)))
            .count(),
        1
    );
    b.disconnect(&p).await;
    b.disconnect(&other).await;
    b.host.shutdown().await;
}

#[tokio::test]
async fn disconnect_releases_board_listener_and_allows_no_stale_operations() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, t) = bridge(dir.path()).await;
    let s = b.resolve(&p, 1, &t).await.unwrap();
    let hub = b.host.board().effects().clone();
    let before = hub.listener_count();
    let mut sub = b.subscribe(&s).await.unwrap();
    assert_eq!(hub.listener_count(), before + 1);
    b.read(&s, LiveRead::Observe(t.clone())).await.unwrap();
    assert!(b.read(&s, LiveRead::Open(fresh())).await.is_err());
    b.disconnect(&p).await;
    assert!(sub.recv().await.is_none());
    assert!(b.subscribe(&s).await.is_err());
    tokio::time::timeout(Duration::from_secs(3), async {
        while hub.listener_count() != before {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    b.host.shutdown().await;
}

#[tokio::test]
async fn a_revocable_caller_cannot_enter_an_unfenced_write() {
    let dir = tempfile::tempdir().unwrap();
    let (b, mut p, t) = bridge(dir.path()).await;
    p.subject = Id::new("phone:device").unwrap();
    let phones = b
        .host
        .phones_or_init(|| Arc::new(goat2_host_mesh::phones::Phones::in_memory()));
    phones.add_phone_for_test("device", "synthetic");
    let _connection = phones.connect("device", "synthetic").unwrap();
    let s = CallerAuthority::new(|| true)
        .scope(b.resolve(&p, 1, &t))
        .await
        .unwrap();
    let mut sub = b.subscribe(&s).await.unwrap();
    b.read(&s, LiveRead::Observe(t.clone())).await.unwrap();
    assert!(b.capabilities(&s).await.unwrap().work_scopes.is_empty());
    assert!(
        b.propose(&s, &fresh(), &input("not admitted"))
            .await
            .is_err()
    );
    let _ = phones.remove(&["device".to_owned()]).await;
    assert_eq!(
        b.authorize(&s, LivePermission::Read).await,
        Err(Code::Revoked)
    );
    assert!(sub.recv().await.is_none());
    assert!(b.resolve(&p, 2, &t).await.is_err());
    b.host.shutdown().await;
}

#[tokio::test]
async fn bot_followup_cannot_silently_steer() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, _) = bridge(dir.path()).await;
    let bot = b
        .host
        .bots()
        .into_iter()
        .find(|b| b.archived_at.is_none())
        .unwrap();
    let s = b
        .resolve(
            &p,
            1,
            &Id::new(format!("bot:{}", bot.bot_id.as_str())).unwrap(),
        )
        .await
        .unwrap();
    let card = b.host.store().card(&bot.session_thread_id).unwrap();
    assert!(goat2_host_core::bot::engine_steers(&b.host, &card));
    assert_eq!(
        b.propose(&s, &fresh(), &input("thread.send:queue example"))
            .await,
        Err(Code::NotAllowed)
    );
    let w = b.propose(&s, &fresh(), &input("example")).await.unwrap();
    assert_eq!(w.title.as_str(), "thread.send:bot");
    assert!(
        b.propose(&s, &fresh(), &input("thread.send:steer example"))
            .await
            .is_err()
    );
    b.host.shutdown().await;
}

#[tokio::test]
async fn uncertain_receipts_and_overflow_are_isolated() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, t) = bridge(dir.path()).await;
    let s = b.resolve(&p, 1, &t).await.unwrap();
    let make = |seq| {
        let j = Job::new(&s, "thread.send", Activity::ThreadSend).unwrap();
        let r = receipts::Record {
            job: j.work.job_id.clone(),
            key: format!("key-{seq}"),
            args: receipts::digest(&["task"]),
            delivery: receipts::digest(&["task"]),
            target: t.as_str().into(),
            delegated: false,
            after: seq,
        };
        (j, r)
    };
    let (mut old, r) = make(1);
    old.acknowledge(
        r,
        Err(crate::api::command_error(
            crate::api::Reason::UnknownOutcome,
            "lost reply",
        )),
    );
    assert_eq!(old.work.state, State::Unknown);
    let (mut recent, r) = make(8);
    recent.acknowledge(
        r,
        Ok(goat2_contracts::CommandValue {
            input_id: Some(goat2_contracts::InputId::new("later")),
            ..Default::default()
        }),
    );
    b.with_call(&s, |call| {
        let a = call.insert(old)?;
        let b = call.insert(recent)?;
        call.isolate(1);
        assert!(
            call.jobs[&a.job_id]
                .work
                .summary
                .as_ref()
                .unwrap()
                .as_str()
                .contains("limit")
        );
        assert_eq!(call.jobs[&b.job_id].work.state, State::Accepted);
        let line = goat2_contracts::LogLine::new(
            9,
            "2026-12-17T00:00:00Z",
            serde_json::from_value(
                serde_json::json!({"type":"run.finished","runId":"other","outcome":"completed"}),
            )
            .unwrap(),
        );
        assert!(!call.missed(&line));
        Ok(())
    })
    .unwrap();
    b.host.shutdown().await;
}

#[tokio::test]
async fn active_bot_negotiates_delivery_with_its_own_session() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    fake.without_steering();
    let caps = crate::engine::codex::codex_capabilities();
    assert!(caps.turns.supports_active_steering);
    fake.set_live_capabilities(Some(caps));
    let (b, p, _) = with_engine(dir.path(), fake.clone()).await;
    let bot = b
        .host
        .bots()
        .into_iter()
        .find(|b| b.archived_at.is_none())
        .unwrap();
    let s = b
        .resolve(
            &p,
            1,
            &Id::new(format!("bot:{}", bot.bot_id.as_str())).unwrap(),
        )
        .await
        .unwrap();
    let start = b.propose(&s, &fresh(), &input("first")).await.unwrap();
    b.decide(
        &s,
        &fresh(),
        start.request_id.as_ref().unwrap(),
        yes(&start),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&bot.session_thread_id).is_none() {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    assert!(
        b.propose(&s, &fresh(), &input("thread.send:queue test"))
            .await
            .is_err()
    );
    let send = b.propose(&s, &fresh(), &input("second")).await.unwrap();
    b.decide(&s, &fresh(), send.request_id.as_ref().unwrap(), yes(&send))
        .await
        .unwrap();
    let status = b.read(&s, LiveRead::CheckWork(send.job_id)).await.unwrap();
    assert!(matches!(status.state, State::Accepted | State::Running));
    b.disconnect(&p).await;
    b.host.shutdown().await;
}

#[tokio::test]
async fn replay_for_a_newer_input_does_not_skip_an_older_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, t) = bridge(dir.path()).await;
    let s = b.resolve(&p, 1, &t).await.unwrap();
    let proposed = b.propose(&s, &fresh(), &input("test")).await.unwrap();
    let accepted = b
        .decide(
            &s,
            &fresh(),
            proposed.request_id.as_ref().unwrap(),
            yes(&proposed),
        )
        .await
        .unwrap();
    b.with_call(&s,|c|{
        // A refresh begun on a later job completes after this older job joins.
        let later=goat2_contracts::LogLine::new(101,"2026-12-17T00:00:00Z",
            serde_json::from_value(serde_json::json!({"type":"run.finished","runId":"unrelated","outcome":"completed"})).unwrap());
        c.line(&later)?;
        assert!(c.missed(&later));
        Ok(())
    }).unwrap();
    let mut sub = b.subscribe(&s).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let LiveUpdate::Work(w) = sub.recv().await.unwrap()
                && w.job_id == accepted.job_id
                && w.state == State::Succeeded
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    b.disconnect(&p).await;
    b.host.shutdown().await;
}

#[tokio::test]
async fn canonical_identity_and_revisions_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let (b, mut p, t) = bridge(dir.path()).await;
    p.subject = Id::new("local:owner").unwrap();
    p.epoch = Id::new("1").unwrap();
    p.connection = Id::new(format!("conn:{}", Uuid::new_v4())).unwrap();
    let raw = t.as_str().strip_prefix("thread:").unwrap_or(t.as_str());
    let target = Id::new(format!("thread:{raw}")).unwrap();
    assert_eq!(b.resolve(&p, 0, &target).await, Err(Code::ScopeChanged));
    assert_eq!(
        b.resolve(&p, 1, &Id::new(raw).unwrap()).await,
        Err(Code::NotAllowed)
    );
    for invalid in ["loopback", "local:guest", "phone:unpaired"] {
        let mut unknown = p.clone();
        unknown.subject = Id::new(invalid).unwrap();
        assert_eq!(b.resolve(&unknown, 1, &target).await, Err(Code::NotAllowed));
    }
    let s = b.resolve(&p, 4, &target).await.unwrap();
    assert_eq!(s.host.as_str(), "local");
    assert_eq!(s.kind, Kind::Thread);
    for prior in [0, 1, 4] {
        assert_eq!(b.resolve(&p, prior, &target).await, Err(Code::ScopeChanged));
    }
    let mut sub = b.subscribe(&s).await.unwrap();
    let w = b.propose(&s, &fresh(), &input("example")).await.unwrap();
    assert_eq!(w.target_ref, target);
    let bot = b
        .host
        .bots()
        .into_iter()
        .find(|b| b.archived_at.is_none())
        .unwrap();
    let wrong = Id::new(format!("bot:{}:thread:{raw}", bot.bot_id.as_str())).unwrap();
    assert_eq!(b.resolve(&p, 5, &wrong).await, Err(Code::NotAllowed));
    let tab = Id::new(format!(
        "bot:{}:thread:{}",
        bot.bot_id.as_str(),
        bot.session_thread_id.as_str()
    ))
    .unwrap();
    let bot_scope = b.resolve(&p, 9, &tab).await.unwrap();
    assert_eq!(bot_scope.kind, Kind::Bot);
    assert_eq!(bot_scope.selected, tab);
    assert!(sub.recv().await.is_none());
    assert!(
        b.decide(
            &bot_scope,
            &fresh(),
            w.request_id.as_ref().unwrap(),
            yes(&w)
        )
        .await
        .is_err()
    );
    b.disconnect(&p).await;
    b.host.shutdown().await;
}

#[tokio::test]
async fn only_open_chat_tabs_owned_by_the_selected_bot_bind() {
    use goat2_contracts::BotChatTabAction;
    let dir = tempfile::tempdir().unwrap();
    let (b, p, _) = bridge(dir.path()).await;
    let bot = b
        .host
        .bots()
        .into_iter()
        .find(|b| b.archived_at.is_none())
        .unwrap();
    let tab = |action| ClientFrame::BotChatTab {
        machine: None,
        expected_pool_owner: None,
        bot_id: bot.bot_id.clone(),
        action,
        req_id: "req".into(),
        client_request_id: Uuid::new_v4().to_string(),
    };
    let thread = b
        .host
        .command(tab(BotChatTabAction::Open {
            title: Some("Live test".into()),
            model_selection: None,
        }))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let t = Id::new(format!(
        "bot:{}:thread:{}",
        bot.bot_id.as_str(),
        thread.as_str()
    ))
    .unwrap();
    let s = b.resolve(&p, 1, &t).await.unwrap();
    assert_eq!(s.target.as_str(), thread.as_str());
    assert_eq!(s.kind, Kind::Bot);
    assert!(
        b.resolve(
            &p,
            2,
            &Id::new(format!("thread:{}", thread.as_str())).unwrap()
        )
        .await
        .is_err()
    );
    let card = b.read(&s, LiveRead::Open(t.clone())).await.unwrap();
    assert_eq!(card.links[0].target_ref, t);
    b.host
        .command(tab(BotChatTabAction::Close { thread_id: thread }))
        .await
        .unwrap();
    assert_eq!(
        b.authorize(&s, LivePermission::Read).await,
        Err(Code::Revoked)
    );
    assert!(b.resolve(&p, 2, &t).await.is_err());
    b.host.shutdown().await;
}

#[tokio::test]
async fn synchronized_peer_cards_never_become_local_work() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, t) = bridge(dir.path()).await;
    let links = goat2_host_mesh::remote_links::RemoteLinks::new();
    assert!(b.host.set_remote_links(links.clone()).is_ok());
    let mut card = b.target(&t).unwrap().0;
    card.id = ThreadId::new("remote-thread");
    card.has_delivered_conversation = Some(true);
    card.latest_answer_excerpt = "peer answer sk-proj-ABCDEFGHIJKLMNOP1234".into();
    let hub = links.hub();
    let mut feed = hub
        .attach(goat2_contracts::MachineRef {
            node_id: "peer-a".into(),
            name: "A".into(),
        })
        .unwrap();
    feed.set_reachable(true);
    feed.apply(|cards| {
        cards.begin_replay();
        cards.changed(card.clone());
        (
            cards.caught_up(goat2_contracts::Epoch::new("peer"), card.card_seq),
            (),
        )
    });
    let target = Id::new("thread:remote-thread").unwrap();
    let scope = b.resolve(&p, 1, &target).await.unwrap();
    assert_eq!(scope.host.as_str(), "peer:peer-a");
    assert!(b.initial_context(&scope).await.unwrap().is_empty());
    assert_eq!(
        b.propose(&scope, &fresh(), &input("do work")).await,
        Err(Code::NotAllowed)
    );
    assert!(
        b.read(&scope, LiveRead::Find(input("workspace.list")))
            .await
            .is_err()
    );
    let mut sub = b.subscribe(&scope).await.unwrap();
    let read = b
        .read(&scope, LiveRead::Observe(target.clone()))
        .await
        .unwrap();
    assert_eq!(read.target_ref, target);
    assert_eq!(read.state, State::Succeeded);
    card.card_seq += 1;
    card.title = "updated".into();
    card.has_delivered_conversation = Some(false);
    feed.apply(|cards| (cards.changed(card.clone()), ()));
    tokio::time::timeout(Duration::from_secs(4), async {
        while !matches!(sub.recv().await.unwrap(), LiveUpdate::Resync) {}
    })
    .await
    .unwrap();
    assert!(b.initial_context(&scope).await.unwrap().is_empty());
    feed.set_reachable(false);
    assert_eq!(
        b.authorize(&scope, LivePermission::Read).await,
        Err(Code::Revoked)
    );
    assert!(sub.recv().await.is_none());
    b.host.shutdown().await;
}

#[tokio::test]
async fn phone_reads_require_live_transport_authority() {
    let dir = tempfile::tempdir().unwrap();
    let (b, mut p, t) = bridge(dir.path()).await;
    p.subject = Id::new("phone:paired").unwrap();
    let phones = b
        .host
        .phones_or_init(|| Arc::new(goat2_host_mesh::phones::Phones::in_memory()));
    phones.add_phone_for_test("paired", "synthetic");
    let _connection = phones.connect("paired", "synthetic").unwrap();
    assert_eq!(b.resolve(&p, 1, &t).await, Err(Code::NotAllowed));
    let denied = CallerAuthority::new(|| false);
    assert_eq!(
        denied.clone().scope(b.resolve(&p, 1, &t)).await,
        Err(Code::NotAllowed)
    );
    let active = Arc::new(AtomicBool::new(true));
    let gate = active.clone();
    let guard = CallerAuthority::new(move || gate.load(Ordering::Acquire));
    let scope = guard.clone().scope(b.resolve(&p, 1, &t)).await.unwrap();
    let mut sub = b.subscribe(&scope).await.unwrap();
    let event = fresh();
    let w = b
        .propose(&scope, &event, &input("thread.status"))
        .await
        .unwrap();
    assert_eq!(w.state, State::Succeeded);
    assert!(w.request_id.is_none());
    assert!(
        b.propose(&scope, &fresh(), &input("workspace.list"))
            .await
            .is_err()
    );
    assert!(
        b.propose(&scope, &fresh(), &input("thread.send:queue change"))
            .await
            .is_err()
    );
    assert!(b.resolve(&p, 2, &t).await.is_err());
    assert_eq!(
        denied
            .scope(b.propose(&scope, &fresh(), &input("thread.list")))
            .await,
        Err(Code::Revoked)
    );
    assert!(sub.recv().await.is_none());
    let mut another = p.clone();
    another.session = fresh();
    let scope = guard.scope(b.resolve(&another, 1, &t)).await.unwrap();
    let mut subscription = b.subscribe(&scope).await.unwrap();
    active.store(false, Ordering::Release);
    assert!(matches!(
        subscription.initial_context().await,
        Err(Code::Revoked)
    ));
    assert_eq!(
        b.propose(&scope, &fresh(), &input("thread.status")).await,
        Err(Code::Revoked)
    );
    b.host.shutdown().await;
}

#[tokio::test]
async fn explicit_read_proposals_are_idempotent_and_publish_work() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, t) = bridge(dir.path()).await;
    let s = b.resolve(&p, 1, &t).await.unwrap();
    let mut sub = b.subscribe(&s).await.unwrap();
    let key = fresh();
    let a = input("thread.search Example");
    let (one, two) = tokio::join!(b.propose(&s, &key, &a), b.propose(&s, &key, &a));
    let w = one.unwrap();
    assert_eq!(w.state, State::Succeeded);
    assert_eq!(w.job_id, two.unwrap().job_id);
    assert!(w.request_id.is_none());
    assert_eq!(w.links[0].target_ref, t);
    assert_eq!(
        b.propose(&s, &key, &input("thread.status")).await,
        Err(Code::NotAllowed)
    );
    assert_eq!(
        b.propose(&s, &key, &input("send instead")).await,
        Err(Code::NotAllowed)
    );
    assert!(
        b.propose(&s, &fresh(), &input("thread.read thread:wrong"))
            .await
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let LiveUpdate::Work(update) = sub.recv().await.unwrap()
                && update.job_id == w.job_id
                && update.state == State::Succeeded
            {
                assert_eq!(update, w);
                break;
            }
        }
    })
    .await
    .unwrap();
    for message in [
        "thread.launch inspect",
        "thread.send:queue thread.list",
        "thread.list_extra",
        "screen.app observe",
        "goat_call memory.search",
    ] {
        let w = b.propose(&s, &fresh(), &input(message)).await.unwrap();
        assert_eq!(w.state, State::NeedsConfirmation);
    }
    assert!(
        b.host
            .store()
            .fold(&ThreadId::new(s.target.as_str()))
            .unwrap()
            .queued_inputs
            .is_empty()
    );
    b.disconnect(&p).await;
    b.host.shutdown().await;
}

#[tokio::test]
async fn startup_context_is_limited_to_the_selected_bot_chat() {
    use goat2_contracts::{BotChatTabAction, LiveV2Role};
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    let (b, p, _) = with_engine(dir.path(), fake.clone()).await;
    let bot = b
        .host
        .bots()
        .into_iter()
        .find(|b| b.archived_at.is_none())
        .unwrap();
    let main = Id::new(format!("bot:{}", bot.bot_id.as_str())).unwrap();
    let scope = b.resolve(&p, 1, &main).await.unwrap();
    assert!(b.initial_context(&scope).await.unwrap().is_empty());
    let tab_scope = {
        let thread = b
            .host
            .command(ClientFrame::BotChatTab {
                machine: None,
                expected_pool_owner: None,
                bot_id: bot.bot_id.clone(),
                action: BotChatTabAction::Open {
                    title: Some("Second chat".into()),
                    model_selection: None,
                },
                req_id: "open".into(),
                client_request_id: Uuid::new_v4().to_string(),
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();
        let tab = Id::new(format!("{}:thread:{}", main.as_str(), thread.as_str())).unwrap();
        let mut other = p.clone();
        other.session = fresh();
        b.resolve(&other, 1, &tab).await.unwrap()
    };
    for (scope, message) in [(scope, "first chat"), (tab_scope, "second chat")] {
        let thread = ThreadId::new(scope.target.as_str());
        let proposal = b.propose(&scope, &fresh(), &input(message)).await.unwrap();
        b.decide(
            &scope,
            &fresh(),
            proposal.request_id.as_ref().unwrap(),
            yes(&proposal),
        )
        .await
        .unwrap();
        let card = || b.host.store().card(&thread).unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&thread).is_none() {
                tokio::task::yield_now().await;
            }
            // Bot prompts can exceed the card excerpt. Emit a known answer.
            assert!(fake.finish_turn(&thread, &format!("reply to {message}")));
            while !card().latest_answer_excerpt.contains(message) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        // The run writes more after its answer, and a log that moves gives an empty context.
        let (mut subscription, items) = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let mut subscription = b.subscribe(&scope).await.unwrap();
                let items = subscription.initial_context().await.unwrap();
                if !items.is_empty() {
                    return (subscription, items);
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(items.len(), 3);
        assert!(items[0].text.contains(&card().title));
        assert_eq!(items[1].role, LiveV2Role::User);
        assert_eq!(items[1].text, message);
        assert_eq!(items[2].role, LiveV2Role::Assistant);
        assert!(items[2].text.contains(message));
        assert!(subscription.initial_context().await.unwrap().is_empty());
    }
    b.host.shutdown().await;
}

fn yes(work: &Work) -> LiveDecision {
    LiveDecision::Approve(work.approval.as_ref().map(|a| a.digest.clone()))
}

#[tokio::test]
async fn an_approval_runs_only_the_payload_that_was_shown() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, t) = bridge(dir.path()).await;
    let s = b.resolve(&p, 1, &t).await.unwrap();
    let long = format!("thread.send:queue {}", "word ".repeat(40));
    let shown = b.propose(&s, &fresh(), &input(&long)).await.unwrap();
    let other = b
        .propose(&s, &fresh(), &input("thread.send:queue something else"))
        .await
        .unwrap();
    let approval = shown.approval.clone().expect("the exact payload");
    assert_eq!(approval.action.as_str(), "thread.send:queue");
    assert_eq!(approval.text.as_str(), "word ".repeat(40).trim());
    assert_ne!(approval.digest, other.approval.as_ref().unwrap().digest);
    // Queue and steer send the same words with a different effect.
    let steer = b
        .propose(&s, &fresh(), &input("thread.send:steer something else"))
        .await
        .unwrap();
    assert_ne!(
        steer.approval.unwrap().digest,
        other.approval.as_ref().unwrap().digest
    );

    let request = shown.request_id.as_ref().unwrap();
    let key = fresh();
    for wrong in [LiveDecision::Approve(None), yes(&other)] {
        assert_eq!(
            b.decide(&s, &key, request, wrong).await,
            Err(Code::NotAllowed)
        );
    }
    // A refused approval leaves the request open for the right one, and the payload leaves with it.
    let accepted = b.decide(&s, &key, request, yes(&shown)).await.unwrap();
    assert!(accepted.approval.is_none() && accepted.request_id.is_none());
    // The same event with another payload is not a retry.
    assert!(b.decide(&s, &key, request, yes(&other)).await.is_err());
    b.host.shutdown().await;
}

#[tokio::test]
async fn text_that_can_look_different_from_what_is_sent_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (b, p, t) = bridge(dir.path()).await;
    let s = b.resolve(&p, 1, &t).await.unwrap();
    for text in [
        "run \u{202e}gnp.exe",
        "a\u{200b}b",
        "a\u{0007}b",
        "a\rb",
        "a\u{ad}b",
        "a\u{3164}b",
    ] {
        assert_eq!(
            b.propose(&s, &fresh(), &input(text)).await,
            Err(Code::InvalidFrame)
        );
    }
    for text in ["two\nlines", "👩\u{200d}💻 배포해 줘"] {
        assert!(b.propose(&s, &fresh(), &input(text)).await.is_ok());
    }
    b.host.shutdown().await;
}
