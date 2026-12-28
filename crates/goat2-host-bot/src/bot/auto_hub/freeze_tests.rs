//! Drive the actual reservation, seal and Grant over the in-process authenticated mesh.
use super::*;
use crate::bot::{pool_view, registry};
use crate::control_plane::{ControlPlaneConfig, ControlPlaneMode};
use crate::core::HostOptions;
use std::path::Path;

async fn solo(root: &Path, me: &str, member: bool) -> Host {
    let (store, _) = crate::store::LaneAStore::open(root).unwrap();
    let mut opts = HostOptions::new(root.to_owned(), 0, "fixture".into(), "/local-only".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(root).unwrap(),
    )
    .unwrap();
    host.set_machine(goat2_contracts::MachineRef {
        node_id: me.into(),
        name: me.into(),
    });
    host.bot_services().pool_switch.set(true).unwrap();
    host.bot_services()
        .pool_on
        .store(true, std::sync::atomic::Ordering::Relaxed);
    // Drive the coordinator explicitly. On restart, load the persisted profiles under
    // its transition lock before exposing the replacement control plane.
    let lock = host.bot_services().auto_hub.transitions.lock().await;
    if load(&host).unwrap().is_some() {
        host.start(&[]).await.unwrap();
    } else {
        registry::retry_initial_main(&host).unwrap();
        if member {
            // A higher activity rank than the assigned origin triggers adoption.
            let main = host.bot(&goat2_contracts::BotId::from("goat")).unwrap();
            registry::create_bot(
                &host,
                "Planner".into(),
                "Plan".into(),
                main.face,
                main.default_model_selection,
                goat2_contracts::BotRole::Member,
            )
            .unwrap();
        }
    }
    let cp = ControlPlaneHandle::start(ControlPlaneConfig {
        mode: ControlPlaneMode::Auto,
        ..ControlPlaneConfig::standalone(root.to_owned(), me.into())
    })
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp).is_ok());
    let n = node(&host).unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        while !n
            .read(|s| {
                s.home.as_deref() == Some(me)
                    && s.entry_format_of(n.id()) >= goat2_control::state::HUB_ENTRY_VERSION
            })
            .await
            || leader(&n).is_err()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("leading solo with current entry format");
    if n.read(|s| s.hub.is_none()).await {
        init(&host).await.unwrap();
    }
    drop(lock);
    host
}

#[tokio::test]
async fn a_computer_that_replaces_another_offers_no_history_unless_it_is_sealed() {
    use goat2_host_mesh::device_replacement as intent;
    let dir = tempfile::tempdir().unwrap();
    let host = solo(dir.path(), "second", true).await;
    let roster = state(&host).await.unwrap().roster;
    let offered = async || {
        replacement::offered_rank(&host, roster.clone())
            .await
            .unwrap()
    };
    let real = rank::activity(&host, roster.clone()).await.unwrap();
    assert_eq!(real.members, 1);
    assert_eq!(offered().await, real);
    let ask = |target: &str| {
        let asked = intent::Request {
            target_node_id: target.into(),
            prefer_make_hub: true,
            replacing_node_id: Some("first".into()),
            expected_previous_hub_node_id: None,
        };
        intent::arm(dir.path(), asked, intent::now_ms()).unwrap();
    };
    ask("another-computer");
    assert_eq!(
        offered().await,
        real,
        "a copied data folder changes nothing"
    );
    ask("second");
    assert_eq!(offered().await, Rank::default());
    // Joining freezes its writes first. That alone must not bring its history back.
    barrier::freeze(&host).await.unwrap();
    assert_eq!(offered().await, Rank::default());
    // Its bots are already promised to the fleet with the rank it sealed.
    let sealed = dir.path().join("control-adoption.json");
    std::fs::write(&sealed, "{}").unwrap();
    assert_eq!(offered().await, real);
    std::fs::remove_file(sealed).unwrap();
    barrier::thaw(&host);
    assert_eq!(offered().await, Rank::default());
    intent::cancel(dir.path()).unwrap();
    assert_eq!(offered().await, real);
    stop(host).await;
}

async fn stop(host: Host) {
    let cp = host.control_plane();
    host.shutdown().await;
    cp.shutdown().await;
}

async fn assign(first: &Host, second: &Host) -> Assignment {
    let n = node(second).unwrap();
    let record = Assignment {
        mesh: "fixture".into(),
        founder: "first".into(),
        origin: "second".into(),
        cluster: n.lineage().id.clone(),
        operation: Uuid::new_v4().to_string(),
    };
    for host in [first, second] {
        pin(host, "first", record.clone()).unwrap();
    }
    propose(
        &n,
        HubCommand::Assign {
            generation: 1,
            digest: record.digest().unwrap(),
        },
    )
    .await
    .unwrap();
    record
}

fn mesh(first: &Host, second: &Host) -> Mesh {
    Mesh {
        me: "first".into(),
        scope: "fixture".into(),
        founder: Some("first".into()),
        peers: BTreeMap::from([("second".into(), "second".into())]),
        fixtures: Some(Arc::new(BTreeMap::from([
            ("first".into(), first.clone()),
            ("second".into(), second.clone()),
        ]))),
    }
}

#[tokio::test]
async fn busy_drain_and_failed_fresh_seal_leave_admission_open() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = solo(a.path(), "first", true).await;
    let second = solo(b.path(), "second", false).await;
    let record = assign(&first, &second).await;
    let link = mesh(&first, &second);
    let ticket = first.bot_admission().enter(a.path()).unwrap();
    let err = join(&first, &link, &record, "second").await.unwrap_err();
    assert!(err.contains("admitted"), "{err}");
    assert!(!first.bot_runtime().bot_writes_frozen(&first));
    assert!(!a.path().join("hub-writes.frozen").try_exists().unwrap());
    drop(ticket);

    // Reserve is only an invitation. No learner has joined the actual fleet.
    pool_brain::keep_auto(&second, node(&second).unwrap()).await;
    assert_eq!(state(&second).await.unwrap().reservations.len(), 2);
    let write = second.bot_runtime().begin_bot_write(&second).await.unwrap();
    write.finish(&second).await.unwrap();

    let writer = transfer::hold_seal(&first);
    let err = join(&first, &link, &record, "second").await.unwrap_err();
    assert!(err.contains("writers"), "{err}");
    drop(writer);
    assert!(!first.bot_runtime().bot_writes_frozen(&first));
    assert!(!a.path().join("hub-writes.frozen").try_exists().unwrap());
    // The seal can also fail after creating the spool but before saving a snapshot.
    first
        .bot_services()
        .auto_hub
        .refuse_copies
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let err = join(&first, &link, &record, "second").await.unwrap_err();
    assert_eq!(err, "Hub replica store unavailable");
    assert!(a.path().join("hub-transfer.sqlite").is_file());
    assert!(!first.bot_runtime().bot_writes_frozen(&first));
    assert!(state(&second).await.unwrap().grant.is_none());
    stop(first).await;
    stop(second).await;
}

#[tokio::test]
async fn cancelling_before_retirement_rolls_back_only_a_fresh_drain() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = solo(a.path(), "first", false).await;
    let second = solo(b.path(), "second", false).await;
    let record = assign(&first, &second).await;
    let link = mesh(&first, &second);
    // Equal ranks select a plain retirement. Block its last await before cutover.
    let lock = first.bot_services().pool_join.lock().await;
    tokio::time::timeout(Duration::from_secs(15), async {
        tokio::select! {
            reply = join(&first, &link, &record, "second") => panic!("unexpected cutover: {reply:?}"),
            () = async {
                while !first.bot_runtime().bot_writes_frozen(&first) {
                    tokio::task::yield_now().await;
                }
            } => {}
        }
    }).await.expect("waiting for retirement under the local freeze");
    drop(lock);
    assert!(first.bot_admission().enter(a.path()).is_ok());
    assert!(!a.path().join("hub-writes.frozen").try_exists().unwrap());
    stop(first).await;
    stop(second).await;
}

#[tokio::test]
async fn startup_recovers_an_unsealed_drain_before_unreachable_discovery() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = solo(a.path(), "first", true).await;
    let second = solo(b.path(), "second", false).await;
    assign(&first, &second).await;
    let ticket = first.bot_admission().enter(a.path()).unwrap();
    // The prior release wrote a durable marker before discovering the active ticket.
    assert!(barrier::freeze(&first).await.is_err());
    drop(ticket);
    stop(first).await;
    stop(second.clone()).await;

    let first = solo(a.path(), "first", true).await;
    let lock = first.bot_services().auto_hub.transitions.lock().await;
    assert!(first.bot_runtime().bot_writes_frozen(&first));
    pool_brain::revoke_auto(&first);
    let _peers = tests::connect_learner(&BTreeMap::from([
        ("first".into(), first.clone()),
        ("second".into(), second),
    ]));
    first
        .bot_services()
        .auto_hub
        .before_describe
        .set(|host| {
            assert!(pool_brain::held(host).is_some());
            assert!(pool_view::brain_for_clients(host).is_some());
            assert!(!host.bot_runtime().bot_writes_frozen(host));
        })
        .unwrap();
    let mut previous = None;
    let err = tick(&first, &mut previous).await.unwrap_err();
    assert!(err.contains("elected Hub leader"), "{err}");
    assert!(previous.is_some());
    // The same generation can lose its cached projection independently of the lease.
    pool_view::set_brain(&first, None);
    assert_eq!(tick(&first, &mut previous).await.unwrap_err(), err);
    assert!(pool_brain::held(&first).is_some());
    assert!(pool_view::brain_for_clients(&first).is_some());
    assert!(!first.bot_runtime().bot_writes_frozen(&first));
    assert!(first.bot_admission().enter(a.path()).is_ok());
    drop(lock);
    stop(first).await;
}

#[tokio::test]
async fn unreadable_adoption_history_cannot_prove_an_old_drain_safe() {
    let dir = tempfile::tempdir().unwrap();
    let first = solo(dir.path(), "first", false).await;
    pin(
        &first,
        "first",
        Assignment {
            mesh: "fixture".into(),
            founder: "first".into(),
            origin: "second".into(),
            cluster: Uuid::new_v4().to_string(),
            operation: Uuid::new_v4().to_string(),
        },
    )
    .unwrap();
    barrier::freeze(&first).await.unwrap();
    let db = dir.path().join("hub-transfer.sqlite");
    std::fs::write(&db, b"damaged").unwrap();
    let err = tick(&first, &mut None).await.unwrap_err();
    assert!(err.contains("Cannot verify Hub adoption history"), "{err}");
    assert!(first.bot_runtime().bot_writes_frozen(&first));
    assert_eq!(std::fs::read(db).unwrap(), b"damaged");
    stop(first).await;
}

#[tokio::test]
async fn lost_grant_reply_survives_restart_and_a_failed_seal_retry() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = solo(a.path(), "first", true).await;
    let second = solo(b.path(), "second", false).await;
    let record = assign(&first, &second).await;
    *first.bot_services().auto_hub.lose_reply.lock().unwrap() = Some("grant");
    let err = join(&first, &mesh(&first, &second), &record, "second")
        .await
        .unwrap_err();
    assert_eq!(err, "lost Hub reply");
    let grant = state(&second).await.unwrap().grant.unwrap();
    assert!(first.bot_runtime().bot_writes_frozen(&first));
    stop(first).await;

    let first = solo(a.path(), "first", true).await;
    let lock = first.bot_services().auto_hub.transitions.lock().await;
    tick(&first, &mut None).await.unwrap();
    assert!(first.bot_runtime().bot_writes_frozen(&first));
    assert_eq!(
        transfer::seal(
            &first,
            grant.destination.clone(),
            grant.generation + 1,
            grant.node,
            &grant.operation
        )
        .await
        .unwrap_err(),
        "conflicting Hub grant request"
    );
    let writer = transfer::hold_seal(&first);
    let err = join(&first, &mesh(&first, &second), &record, "second")
        .await
        .unwrap_err();
    assert!(err.contains("writers"), "{err}");
    drop(writer);
    assert!(first.bot_runtime().bot_writes_frozen(&first));
    assert!(a.path().join("hub-writes.frozen").try_exists().unwrap());
    assert_eq!(state(&second).await.unwrap().grant.as_ref(), Some(&grant));
    drop(lock);
    stop(first).await;
    stop(second).await;
}

/// The person writes to the bot on this computer.
fn person_writes(host: &Host, id: &str) {
    let thread = host
        .bot(&goat2_contracts::BotId::from("goat"))
        .unwrap()
        .session_thread_id;
    host.store()
        .append(
            &thread,
            vec![goat2_contracts::LogEvent::UserNotified(
                goat2_contracts::UserNotified {
                    work: None,
                    run_id: None,
                    kind: goat2_contracts::NotifyKind::Result,
                    text: id.into(),
                    source: Some(goat2_contracts::NotificationSource::Session),
                    stall: None,
                    webhook: None,
                },
            )],
        )
        .unwrap();
}

/// A new desktop hands its bots over and then goes away before it joins. The Hub's owner still
/// holds the only copy of its bots under a live lease, so they keep answering.
#[tokio::test]
async fn owner_keeps_writing_while_a_granted_desktop_never_joins() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = solo(a.path(), "first", true).await;
    let second = solo(b.path(), "second", false).await;
    let record = assign(&first, &second).await;
    pool_brain::keep_auto(&second, node(&second).unwrap()).await;
    *first.bot_services().auto_hub.lose_reply.lock().unwrap() = Some("grant");
    let err = join(&first, &mesh(&first, &second), &record, "second")
        .await
        .unwrap_err();
    assert_eq!(err, "lost Hub reply");
    stop(first).await;
    let hub = state(&second).await.unwrap();
    assert!(hub.grant.is_some() && hub.ready() && hub.owner == "second");

    let write = second.bot_runtime().begin_bot_write(&second).await;
    write
        .expect("the owner's bots answer")
        .finish(&second)
        .await
        .unwrap();
    let mut claimed = false;
    transfer::claim_timers(&second, &mut || claimed = true, &mut |why| {
        panic!("timer released: {why}")
    })
    .await
    .expect("timer claim");
    assert!(claimed);
    assert_eq!(
        state(&second).await.unwrap().grant,
        hub.grant,
        "the desktop can still finish joining"
    );

    stop(second).await;
}

/// The same lost answer, and the person kept writing to the owner's bot. Its history is newer now,
/// but the grant is committed: the desktop still finishes joining and opens again.
#[tokio::test]
async fn a_committed_grant_is_finished_after_the_owner_became_more_active() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = solo(a.path(), "first", true).await;
    let second = solo(b.path(), "second", false).await;
    let record = assign(&first, &second).await;
    let link = mesh(&first, &second);
    pool_brain::keep_auto(&second, node(&second).unwrap()).await;
    *first.bot_services().auto_hub.lose_reply.lock().unwrap() = Some("grant");
    join(&first, &link, &record, "second").await.unwrap_err();
    person_writes(&second, "newer");

    let err = join(&first, &link, &record, "second").await.unwrap_err();
    assert!(!err.contains("unresolved"), "{err}");
    assert_eq!(node(&first).unwrap().lineage().id, record.cluster);
    stop(first).await;
    stop(second).await;
}

/// A session clear on this computer, by a person or by a routine that starts fresh.
fn clears(host: &Host, by: goat2_contracts::Actor) {
    let thread = host
        .bot(&goat2_contracts::BotId::from("goat"))
        .unwrap()
        .session_thread_id;
    let cleared = goat2_contracts::SessionCleared {
        reason: goat2_contracts::SessionClearReason::UserClear,
        cleared_by: Some(by),
    };
    let event = goat2_contracts::LogEvent::SessionCleared(cleared);
    host.store().append(&thread, vec![event]).unwrap();
}

/// The owner answers a person while a granted desktop is away, and the person clears that chat. The
/// desktop then comes back and joins, but its older bots do not replace what happened since.
#[tokio::test]
async fn an_older_seal_never_replaces_what_the_owner_accepted_and_cleared_since() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = solo(a.path(), "first", true).await;
    let second = solo(b.path(), "second", false).await;
    let record = assign(&first, &second).await;
    let link = mesh(&first, &second);
    let hosts = BTreeMap::from([
        ("first".to_owned(), first.clone()),
        ("second".to_owned(), second.clone()),
    ]);
    // A short lease, so the move does not wait two minutes for its end.
    let n = node(&second).unwrap();
    let lease = async || {
        let lease = goat2_control::Command::PoolBrainAcquire {
            machine: "second".into(),
            node: n.id(),
            ttl_ms: 15_000,
            wall_ms: n.now_ms(),
            waited_ms: 0,
        };
        n.propose(lease).await.unwrap();
    };
    lease().await;
    *first.bot_services().auto_hub.lose_reply.lock().unwrap() = Some("grant");
    join(&first, &link, &record, "second").await.unwrap_err();
    let write = transfer::begin(&second).await.unwrap();
    person_writes(&second, "accepted after the grant");
    clears(&second, goat2_contracts::Actor::User);
    drop(write);

    tests::route(&hosts);
    join(&first, &link, &record, "second").await.unwrap();
    node(&first).unwrap().record_entry_format().await.unwrap();
    let _peers = tests::connect_from(&hosts, "second");
    let lock = second.bot_services().auto_hub.transitions.lock().await;
    lease().await;
    let mut last = Ok(());
    let hub = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let hub = state(&second).await.unwrap();
            if hub.grant.is_none() {
                return hub;
            }
            let voters = n.metrics_view().voters;
            assert_eq!(voters, ["second"], "the older bots took the Hub");
            last = async {
                if hub.ready() {
                    transfer::adopt(&second, "first").await?;
                }
                transfer::tick(&second).await
            }
            .await;
            // discipline-allow: test-fixed-sleep polls the Hub record inside a bounded timeout
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the adoption ends: {last:?}"));
    assert_eq!(hub.owner, "second", "the newer bots stay");
    assert!(hub.ready() && hub.generation == 1);
    drop(lock);
    stop(first).await;
    stop(second).await;
}

/// The desktop's clock may run ahead of the owner's, so its older bots can carry a later time than a
/// message the owner accepted after the grant. The order of the owner's own log decides.
#[tokio::test]
async fn what_a_person_does_after_a_grant_outranks_its_bots_whatever_the_clocks_say() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = solo(a.path(), "first", true).await;
    let second = solo(b.path(), "second", false).await;
    let record = assign(&first, &second).await;
    pool_brain::keep_auto(&second, node(&second).unwrap()).await;
    person_writes(&second, "before the grant");
    clears(&second, goat2_contracts::Actor::User);
    *first.bot_services().auto_hub.lose_reply.lock().unwrap() = Some("grant");
    let link = mesh(&first, &second);
    join(&first, &link, &record, "second").await.unwrap_err();
    let ahead = pool_brain::now_ms() + goat2_control::state::MAX_BRAIN_SKEW_MS;
    let sealed = rank::Rank {
        latest: ahead + 60_000,
        main: ahead + 60_000,
        members: 9,
    };
    let incumbent = async || {
        let hub = state(&second).await.unwrap();
        transfer::incumbent_rank(&second, &hub).await.unwrap()
    };

    assert!(sealed > incumbent().await, "nothing was written since");
    drop(transfer::begin(&second).await.unwrap());
    let system = goat2_contracts::Actor::System;
    clears(&second, system.clone());
    assert!(sealed > incumbent().await, "a routine is no person");
    person_writes(&second, "after the grant");
    assert!(incumbent().await > sealed);
    clears(&second, system);
    assert!(incumbent().await > sealed, "a routine hides no person");
    clears(&second, goat2_contracts::Actor::User);
    assert!(incumbent().await > sealed, "a person's clear is an act too");
    // The mark is of the first write. A later one does not move it.
    drop(transfer::begin(&second).await.unwrap());
    assert!(incumbent().await > sealed);
    stop(first).await;
    stop(second).await;
}

/// The leader told the desktop to join without its bots. A Grant it sent before that answer arrives
/// late, when the leader's own bots were cleared and rank lower again.
#[tokio::test]
async fn a_grant_that_arrives_after_its_refusal_is_not_committed() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = solo(a.path(), "first", true).await;
    let second = solo(b.path(), "second", false).await;
    let record = assign(&first, &second).await;
    let link = mesh(&first, &second);
    pool_brain::keep_auto(&first, node(&first).unwrap()).await;
    let invite = async || {
        let n = node(&first).unwrap();
        let roster = state(&first).await.unwrap().roster;
        let ask = Request::Reserve {
            assignment: record.clone(),
            source: n.lineage().id.clone(),
            rank: rank::activity(&first, roster).await.unwrap(),
        };
        let invite: Invitation = link.ask(&first, "second", ask).await.unwrap();
        invite
    };
    let invited = invite().await;
    assert!(invited.adopt);
    barrier::freeze(&first).await.unwrap();
    let destination = LineageId {
        n: 1,
        id: record.cluster.clone(),
    };
    let grant = transfer::seal(&first, destination, 1, invited.node, "delayed")
        .await
        .unwrap();
    person_writes(&second, "newer");
    assert!(!invite().await.adopt);
    clears(&second, goat2_contracts::Actor::User);
    let late = async || {
        let request = Request::Grant {
            assignment: record.clone(),
            grant: Box::new(grant.clone()),
        };
        link.ask::<transfer::Adoption>(&first, "second", request)
            .await
    };
    assert_eq!(late().await.unwrap_err(), "adoption was refused");
    assert!(state(&second).await.unwrap().grant.is_none());
    // Asked again before it retired its record, the desktop is the more active one and may adopt.
    assert!(invite().await.adopt);
    assert_eq!(late().await.unwrap(), grant);
    stop(first).await;
    stop(second).await;
}

/// The bots are sealed, but the Hub never recorded the grant and its own bots are newer now. A
/// leader that says so lets this computer join as any other. An older one cannot, so it stays shut.
#[tokio::test]
async fn a_seal_without_a_grant_joins_plainly_only_if_the_leader_can_tell() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = solo(a.path(), "first", true).await;
    let second = solo(b.path(), "second", false).await;
    let record = assign(&first, &second).await;
    let link = mesh(&first, &second);
    pool_brain::keep_auto(&first, node(&first).unwrap()).await;
    pool_brain::keep_auto(&second, node(&second).unwrap()).await;
    barrier::freeze(&first).await.unwrap();
    let destination = LineageId {
        n: 1,
        id: record.cluster.clone(),
    };
    transfer::seal(&first, destination, 1, 42, "lost before the leader")
        .await
        .unwrap();
    assert!(!unsealed(&first).await.unwrap());
    person_writes(&second, "newer");

    let older = &second.bot_services().auto_hub.legacy_archive;
    older.store(true, std::sync::atomic::Ordering::Relaxed);
    let err = join(&first, &link, &record, "second").await.unwrap_err();
    assert_eq!(err, "Previous Hub adoption is unresolved");
    assert!(first.bot_runtime().bot_writes_frozen(&first));
    assert_ne!(node(&first).unwrap().lineage().id, record.cluster);

    older.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = join(&first, &link, &record, "second").await;
    assert_eq!(node(&first).unwrap().lineage().id, record.cluster);
    assert!(state(&second).await.unwrap().grant.is_none());
    assert!(
        first.bot_runtime().bot_writes_frozen(&first),
        "closed until it is a member of the Hub it joined"
    );
    stop(first).await;
    stop(second).await;
}

/// What recovery waits for can change while the Hub's owner, generation and roster stay the same.
#[tokio::test]
async fn a_refused_recovery_is_tried_again_on_the_next_pass() {
    let dir = tempfile::tempdir().unwrap();
    let first = solo(dir.path(), "first", false).await;
    let lock = first.bot_services().auto_hub.transitions.lock().await;
    let n = node(&first).unwrap();
    barrier::freeze(&first).await.unwrap();
    let hub = state(&first).await.unwrap();
    let mut previous = None;
    refresh_owner(&first, &n, &hub, true, &mut previous)
        .await
        .unwrap();
    assert!(
        first.bot_runtime().bot_writes_frozen(&first),
        "nothing proves yet that the bots were not handed over"
    );
    pin(
        &first,
        "first",
        Assignment {
            mesh: "fixture".into(),
            founder: "first".into(),
            origin: "second".into(),
            cluster: Uuid::new_v4().to_string(),
            operation: Uuid::new_v4().to_string(),
        },
    )
    .unwrap();
    refresh_owner(&first, &n, &hub, true, &mut previous)
        .await
        .unwrap();
    assert!(!first.bot_runtime().bot_writes_frozen(&first));
    assert!(pool_brain::held(&first).is_some());
    drop(lock);
    stop(first).await;
}

/// The target confirmed its copy and then went away. The bots stay closed while the move is
/// pending, and the owner gets them back once the target has been silent for long enough.
#[tokio::test]
async fn a_certified_move_is_called_off_when_its_target_stays_away() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let hosts = BTreeMap::from([
        ("first".into(), solo(a.path(), "first", false).await),
        ("second".into(), solo(b.path(), "second", false).await),
    ]);
    let (locks, _) = tests::join_learners(&hosts).await;
    let _peers = tests::connect_learner(&hosts);
    let owner = &hosts["first"];
    let n = node(owner).unwrap();
    // A short lease, so the move does not wait two minutes for its end.
    let lease = goat2_control::Command::PoolBrainAcquire {
        machine: "first".into(),
        node: n.id(),
        ttl_ms: 15_000,
        wall_ms: n.now_ms(),
        waited_ms: 0,
    };
    n.propose(lease).await.unwrap();
    drop(transfer::begin(owner).await.unwrap());
    tests::clean(owner).await;
    transfer::switch(owner, "second", false).await.unwrap();
    tests::clean(owner).await;
    let hub = state(owner).await.unwrap();
    assert!(hub.transfer.is_some() && hub.dirty.is_none());

    tests::reach_all_but(&hosts, &["second"]).await;
    let away = tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            // Until the lease ends the pass only waits.
            match transfer::tick(owner).await {
                // discipline-allow: test-fixed-sleep polls the move inside a bounded timeout
                Ok(()) => tokio::time::sleep(Duration::from_millis(100)).await,
                Err(error) => return error,
            }
        }
    })
    .await
    .expect("the move notices that its target is gone");
    assert_eq!(away, "Hub target not caught up");
    transfer::tick(owner).await.unwrap_err();
    assert!(state(owner).await.unwrap().transfer.is_some());
    let refused = owner.bot_runtime().begin_bot_write(owner).await;
    assert!(refused.is_err(), "a pending move still closes the bots");

    transfer::failing_since(owner, Duration::from_secs(60));
    transfer::tick(owner).await.unwrap_err();
    let hub = state(owner).await.unwrap();
    assert!(hub.ready() && hub.transfer.is_none() && hub.owner == "first");
    pool_brain::keep_auto(owner, n.clone()).await;
    let write = owner.bot_runtime().begin_bot_write(owner).await;
    write
        .expect("the bots answer again")
        .finish(owner)
        .await
        .unwrap();
    drop(locks);
    for host in hosts.into_values() {
        stop(host).await;
    }
}

#[tokio::test]
async fn idle_copy_yields_to_the_owners_first_write() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let hosts = BTreeMap::from([
        ("first".into(), solo(a.path(), "first", false).await),
        ("second".into(), solo(b.path(), "second", false).await),
    ]);
    let (locks, _) = tests::join_learners(&hosts).await;
    let _peers = tests::connect_learner(&hosts);
    let owner = &hosts["first"];
    pool_brain::keep_auto(owner, node(owner).unwrap()).await;
    transfer::tests::race_idle_copy(owner, &hosts["second"]).await;
    drop(locks);
    for host in hosts.into_values() {
        stop(host).await;
    }
}

#[tokio::test]
async fn formation_unsealed_reads_wal_spool_without_shm_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let host = solo(dir.path(), "first", false).await;
    barrier::freeze(&host).await.unwrap();
    // Create a WAL-mode spool with a regular replica slot (no adoption/verified row), then remove -shm.
    transfer::store::reset_open_count(dir.path());
    transfer::seed_slot(dir.path(), "replica", "op", b"payload");
    let _ = std::fs::remove_file(dir.path().join("hub-transfer.sqlite-shm"));
    assert!(
        formation::unsealed(&host).await.unwrap(),
        "WAL spool without -shm and without adoption rows must be unsealed"
    );
    // Now add an `'adoption'` row and remove -shm: must report sealed (false).
    transfer::seed_slot(dir.path(), "adoption", "op2", b"payload");
    let _ = std::fs::remove_file(dir.path().join("hub-transfer.sqlite-shm"));
    assert!(
        !formation::unsealed(&host).await.unwrap(),
        "WAL spool with adoption row must report sealed"
    );
    stop(host).await;
}

#[tokio::test]
async fn multi_chunk_send_copy_reuses_single_session_and_single_store_for_capable_and_legacy_peers()
{
    use goat2_contracts::{BotId, LogEvent, NotifyKind, UserNotified};
    use std::sync::atomic::Ordering;

    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let hosts = BTreeMap::from([
        ("first".into(), solo(a.path(), "first", false).await),
        ("second".into(), solo(b.path(), "second", false).await),
    ]);
    let (locks, _) = tests::join_learners(&hosts).await;
    let _peers = tests::connect_learner(&hosts);
    let owner = &hosts["first"];
    let learner = &hosts["second"];
    pool_brain::keep_auto(owner, node(owner).unwrap()).await;

    // Append > 200 KiB of conversation history so the archive spans >= 4 x 64 KiB chunks.
    let session_tid = owner.bot(&BotId::new("goat")).unwrap().session_thread_id;
    let big_text = "hub-transfer-chunk-payload-".repeat(1200); // ~32 KiB per event
    let write = transfer::begin(owner).await.unwrap();
    for i in 0..8 {
        owner
            .store()
            .append(
                &session_tid,
                vec![LogEvent::UserNotified(UserNotified {
                    work: None,
                    run_id: None,
                    kind: NotifyKind::Result,
                    text: format!("chunk-{i}-{big_text}"),
                    source: None,
                    stall: None,
                    webhook: None,
                })],
            )
            .unwrap();
    }
    drop(write);

    // 1. Capable peer: 1 dial, <=1 Store::open on receiver, BlockEncoded used (>0), legacy 0.
    owner
        .bot_services()
        .auto_hub
        .transfer_dials
        .store(0, Ordering::SeqCst);
    learner
        .bot_services()
        .auto_hub
        .received_encoded_blocks
        .store(0, Ordering::SeqCst);
    learner
        .bot_services()
        .auto_hub
        .received_legacy_blocks
        .store(0, Ordering::SeqCst);
    transfer::store::reset_open_count(b.path());

    let receipt = tests::clean(owner).await;
    let body_capable = transfer::replica_bytes(learner, &receipt).await;
    assert!(
        body_capable.len() > 3 * 64 * 1024,
        "archive must span multiple 64 KiB chunks, got {} B",
        body_capable.len()
    );
    assert_eq!(
        owner
            .bot_services()
            .auto_hub
            .transfer_dials
            .load(Ordering::SeqCst),
        1,
        "multi-chunk send_copy must open exactly 1 transfer session"
    );
    assert!(
        transfer::store::open_count(b.path()) <= 1,
        "receiver must reuse one open Store across all chunks (opens={})",
        transfer::store::open_count(b.path())
    );
    assert!(
        learner
            .bot_services()
            .auto_hub
            .received_encoded_blocks
            .load(Ordering::SeqCst)
            >= 4
    );
    assert_eq!(
        learner
            .bot_services()
            .auto_hub
            .received_legacy_blocks
            .load(Ordering::SeqCst),
        0
    );

    // 2. Legacy peer (no transfer_zstd): still reuses 1 dial and 0 new Store::opens, sends legacy Block.
    learner
        .bot_services()
        .auto_hub
        .legacy_archive
        .store(true, Ordering::SeqCst);
    let write2 = transfer::begin(owner).await.unwrap();
    owner
        .store()
        .append(
            &session_tid,
            vec![LogEvent::UserNotified(UserNotified {
                work: None,
                run_id: None,
                kind: NotifyKind::Result,
                text: format!("legacy-extra-{big_text}"),
                source: None,
                stall: None,
                webhook: None,
            })],
        )
        .unwrap();
    drop(write2);
    owner
        .bot_services()
        .auto_hub
        .transfer_dials
        .store(0, Ordering::SeqCst);
    learner
        .bot_services()
        .auto_hub
        .received_encoded_blocks
        .store(0, Ordering::SeqCst);
    learner
        .bot_services()
        .auto_hub
        .received_legacy_blocks
        .store(0, Ordering::SeqCst);
    transfer::store::reset_open_count(b.path());

    let receipt2 = tests::clean(owner).await;
    let body_legacy = transfer::replica_bytes(learner, &receipt2).await;
    assert!(
        std::str::from_utf8(&body_legacy)
            .unwrap()
            .contains("legacy-extra-")
    );
    assert_eq!(
        owner
            .bot_services()
            .auto_hub
            .transfer_dials
            .load(Ordering::SeqCst),
        1,
        "legacy multi-chunk send_copy must also reuse 1 transfer session"
    );
    assert_eq!(
        transfer::store::open_count(b.path()),
        0,
        "receiver Store must stay open and reused across revisions"
    );
    assert_eq!(
        learner
            .bot_services()
            .auto_hub
            .received_encoded_blocks
            .load(Ordering::SeqCst),
        0
    );
    assert!(
        learner
            .bot_services()
            .auto_hub
            .received_legacy_blocks
            .load(Ordering::SeqCst)
            >= 1
    );

    drop(locks);
    for host in hosts.into_values() {
        stop(host).await;
    }
}
