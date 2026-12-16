//! An empty thread may still have a renderer draft. Auto enrollment preserves it.
use super::*;
use crate::core::HostOptions;
use crate::stall::StallRecorder;
use std::time::Duration;

async fn fixture(dir: &Path) -> (Host, BotProfile, BotProfile) {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let mut opts = HostOptions::new(dir.to_owned(), 1, "test".into(), dir.display().to_string());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.bot_services().pool_switch.set(true).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let main = local_main_bot(&host).unwrap();
    let member = registry::create_bot(
        &host,
        "Planner".into(),
        "Plan".into(),
        main.face.clone(),
        main.default_model_selection.clone(),
        BotRole::Member,
    )
    .unwrap();
    (host, main, member)
}

fn winner(machine: &str, bot_id: &str) -> MainRef {
    MainRef {
        machine: machine.into(),
        bot_id: bot_id.into(),
    }
}

fn apply(host: &Host, main: MainRef) {
    let journal = read_journal(&host.options().data_dir).unwrap();
    auto::apply_main(host, "here", main, journal).unwrap();
}

#[tokio::test]
async fn auto_join_keeps_empty_main_and_does_not_import_member() {
    let dir = tempfile::tempdir().unwrap();
    let (host, main, member) = fixture(dir.path()).await;
    write_journal(
        dir.path(),
        &JoinJournal {
            local_main: LocalMain::Kept,
            main: Some(winner("here", "goat")),
            enrolled: true,
            machine: Some("here".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let prior = host
        .store()
        .read_after(&main.session_thread_id, 0)
        .unwrap()
        .len();
    let remote = winner("remote", "goat");
    apply(&host, remote.clone());
    let archived = host
        .bot(&main.bot_id)
        .expect("the original profile survives");
    assert!(archived.archived_at.is_some());
    assert_eq!(archived.role, BotRole::Member);
    assert_eq!(archived.session_thread_id, main.session_thread_id);
    assert!(host.store().card(&main.session_thread_id).is_some());
    assert_eq!(
        host.store()
            .read_after(&main.session_thread_id, 0)
            .unwrap()
            .len(),
        prior
    );
    assert_eq!(host.bot(&member.bot_id).unwrap(), member);
    assert!(read_journal(dir.path()).unwrap().members.is_empty());
    apply(&host, remote);
    assert_eq!(host.bot(&main.bot_id).unwrap(), archived);
    host.shutdown().await;
}

#[tokio::test]
async fn auto_join_replaces_an_archived_decision_when_owner_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (host, main, member) = fixture(dir.path()).await;
    registry::update_bot(&host, &main.bot_id, |b| {
        b.role = BotRole::Member;
        b.archived_at = Some(crate::util::now_rfc3339());
    })
    .unwrap();
    write_journal(
        dir.path(),
        &JoinJournal {
            local_main: LocalMain::Archived {
                bot_id: main.bot_id.clone(),
                name: main.name.clone(),
            },
            main: Some(winner("first", "goat")),
            enrolled: true,
            machine: Some("here".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let remote = winner("second", "mapped-main");
    apply(&host, remote.clone());
    assert_eq!(read_journal(dir.path()).unwrap().main, Some(remote));
    registry::update_bot(&host, &member.bot_id, |b| b.role = BotRole::Main).unwrap();
    apply(&host, winner("here", member.bot_id.as_str()));
    assert_eq!(
        read_journal(dir.path()).unwrap().local_main,
        LocalMain::Kept
    );
    assert!(host.bot(&main.bot_id).unwrap().archived_at.is_some());
    host.shutdown().await;
}

#[tokio::test]
async fn auto_members_are_fenced_even_before_the_first_brain_lease() {
    use crate::bot::pool_brain;
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};
    let dir = tempfile::tempdir().unwrap();
    let (host, main, member) = fixture(dir.path()).await;
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::from_env(
        dir.path().to_owned(),
        "here".into(),
    ))
    .await
    .unwrap();
    let cluster = uuid::Uuid::new_v4().to_string();
    let leader =
        crate::control_plane::ClusterPeerConfig::new(7, "owner").with_pen_node_id("pen-owner");
    cp.adopt_learner(&cluster, 8, leader).await.unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    assert!(reconcile_auto(&host).await.is_err());
    assert!(!journal_path(dir.path()).exists());
    assert_eq!(host.bot(&main.bot_id).unwrap(), main);
    assert!(mapped_main(&host).is_none());
    let replica =
        crate::bot::pool_sync::build_replica(&host, &main, None, None, "goat", "owner", 1, 1);
    assert!(matches!(
        crate::bot::pool_sync::receive(&host, "owner", replica).await,
        Err(crate::bot::pool_sync::ReplicaRefusal::Unverified(_))
    ));
    assert!(!crate::bot::pool_sync::replica_path(dir.path()).exists());
    let thread = &member.session_thread_id;
    assert!(pool_brain::output_allowed(&host, thread).await.is_err());
    assert!(pool_brain::output_still_valid(&host, thread).is_err());
    assert!(pool_brain::output_permit(&host, thread).is_err());
    assert!(pool_brain::dispatch_fence(&host, thread).is_err());
    host.shutdown().await;
    cp.shutdown().await;
}

async fn initialized_solo(
    dir: &Path,
    mapped: &BotProfile,
    member: &BotProfile,
) -> Arc<crate::control_plane::ControlPlaneHandle> {
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};
    use goat2_control::state::{HUB_ENTRY_VERSION, HubCommand};
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::from_env(dir.to_owned(), "here".into()))
        .await
        .unwrap();
    let node = cp.node().unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        while !node
            .read(|s| {
                s.home.as_deref() == Some("here")
                    && s.entry_format_of(node.id()) >= HUB_ENTRY_VERSION
            })
            .await
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("automatic solo bootstrap");
    let claim = Command::PoolMainClaim {
        machine: "here".into(),
        bot_id: mapped.bot_id.to_string(),
        node: node.id(),
    };
    assert!(matches!(
        node.propose(claim).await.unwrap().1,
        Response::PoolMain { won: true, .. }
    ));
    let roster: BTreeMap<String, String> = [mapped, member]
        .into_iter()
        .map(|bot| (format!("here/{}", bot.bot_id), bot.bot_id.to_string()))
        .collect();
    let init = HubCommand::Initialize {
        owner: "here".into(),
        node: node.id(),
        roster,
    };
    assert!(matches!(
        node.propose(init.into()).await.unwrap().1,
        Response::HubApplied { .. }
    ));
    cp
}

#[tokio::test]
async fn issue_6135_lapsed_owner_recovers_only_under_a_new_fence() {
    exercise_short_lease(true).await;
}

#[tokio::test]
async fn issue_6135_owner_inside_the_check_margin_renews_the_same_fence() {
    exercise_short_lease(false).await;
}

async fn exercise_short_lease(lapse: bool) {
    use crate::bot::pool_brain as brain;
    let dir = tempfile::tempdir().unwrap();
    let (host, main, member) = fixture(dir.path()).await;
    let cp = initialized_solo(dir.path(), &main, &member).await;
    let node = cp.node().unwrap();
    let reply = node
        .propose(Command::PoolBrainAcquire {
            machine: "here".into(),
            node: node.id(),
            ttl_ms: if lapse {
                1
            } else {
                brain::BRAIN_CHECK_MARGIN_MS
            },
            wall_ms: node.now_ms(),
            waited_ms: 0,
        })
        .await
        .unwrap()
        .1;
    let Response::PoolBrain {
        granted: true,
        lease,
    } = reply
    else {
        panic!("initial grant: {reply:?}");
    };
    if lapse {
        tokio::time::timeout(Duration::from_secs(5), async {
            while lease.live_at(node.now_ms()) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    // Keep the periodic keeper out until the member itself has had to recover.
    let join = host.bot_services().pool_join.lock().await;
    apply(&host, winner("here", main.bot_id.as_str()));
    brain::set_held(
        &host,
        Some(brain::HeldBrain {
            machine: lease.holder_machine,
            lease_seq: lease.lease_seq,
            fence: lease.fence,
            expires_at_ms: lease.expires_at_ms,
        }),
    );
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    let thread = &member.session_thread_id;
    tokio::time::timeout(Duration::from_secs(5), brain::output_allowed(&host, thread))
        .await
        .expect("on-demand renewal must not wait for pool_join")
        .unwrap();
    let confirmed = brain::dispatch_fence(&host, thread).unwrap().unwrap();
    assert_eq!(confirmed.bot_id, member.bot_id.as_str());
    let old = node
        .check_brain_fence("here", lease.fence, 0)
        .await
        .unwrap();
    if lapse {
        assert_ne!(confirmed.fence, lease.fence);
        assert!(!old.live);
    } else {
        assert_eq!(confirmed.fence, lease.fence);
        assert!(old.live);
        assert!(old.lease.unwrap().expires_at_ms > lease.expires_at_ms);
    }
    drop(join);
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn auto_mapped_main_policy_and_member_permits_follow_the_applied_roster() {
    use crate::bot::{pool_brain as brain, proactive::memory_sync::*};
    use goat2_control::state::HubCommand;
    let dir = tempfile::tempdir().unwrap();
    let (host, old, mapped) = fixture(dir.path()).await;
    registry::update_bot(&host, &old.bot_id, |b| {
        b.role = BotRole::Member;
        b.archived_at = Some(crate::util::now_rfc3339());
        b.exclude_shared_memory = false;
    })
    .unwrap();
    registry::update_bot(&host, &mapped.bot_id, |b| {
        b.role = BotRole::Main;
        b.exclude_shared_memory = true;
    })
    .unwrap();
    let member = registry::create_bot(
        &host,
        "Assistant".into(),
        "Test".into(),
        old.face.clone(),
        old.default_model_selection.clone(),
        BotRole::Member,
    )
    .unwrap();
    let cp = initialized_solo(dir.path(), &mapped, &member).await;
    let node = cp.node().unwrap();
    let roster = node.read(|s| s.hub.as_ref().unwrap().roster.clone()).await;
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    reconcile_auto(&host).await.unwrap();
    assert_eq!(mapped_main(&host).unwrap().bot_id, mapped.bot_id);
    let join = host.bot_services().pool_join.lock().await;
    let me = brain::BrainCtx {
        machine: "here".into(),
        node: node.id(),
        role: PoolRole::Desktop,
    };
    brain::keep_once(
        &host,
        &brain::NodeBrain(node.clone()),
        &me,
        brain::now_ms(),
        &std::time::Instant::now,
    )
    .await
    .unwrap();
    let thread = &member.session_thread_id;
    brain::output_allowed(&host, thread).await.unwrap();
    assert!(brain::output_still_valid(&host, thread).is_ok());
    assert_eq!(
        brain::dispatch_fence(&host, thread)
            .unwrap()
            .unwrap()
            .bot_id,
        member.bot_id.to_string()
    );
    assert!(
        brain::output_allowed(&host, &old.session_thread_id)
            .await
            .is_err()
    );
    host.memory_service().update_settings(true, false);
    let records = [StructuredProjectActivity::Thread {
        short_id: "abc123".into(),
        state: StructuredThreadState::Completed,
        updated_date: "2026-12-14".into(),
    }];
    assert_eq!(
        sync_project_memory_cas(&host, "sample", &records)
            .await
            .unwrap(),
        MemorySyncOutcome::SkippedPolicy
    );
    use crate::bot::proactive::checkpoint::{ClaimDecision, claim_before_emit, claim_file_path};
    let legacy = crate::bot::pool_sync::replica_path(dir.path());
    std::fs::write(&legacy, b"unusable legacy data").unwrap();
    let request = claim_before_emit(
        &host,
        Some(&mapped.session_thread_id),
        mapped.bot_id.as_str(),
        "sample",
        &[],
        brain::now_ms() as i64,
    )
    .await
    .unwrap();
    assert!(matches!(request, ClaimDecision::Claimed(_)));
    assert!(claim_file_path(dir.path(), mapped.bot_id.as_str()).exists());
    assert!(!claim_file_path(dir.path(), old.bot_id.as_str()).exists());
    assert_eq!(std::fs::read(legacy).unwrap(), b"unusable legacy data");
    let update = HubCommand::Roster {
        generation: 1,
        roster_revision: 1,
        roster,
    };
    assert!(matches!(
        node.propose(update.into()).await.unwrap().1,
        Response::HubApplied { .. }
    ));
    assert!(brain::output_still_valid(&host, thread).is_err());
    brain::output_allowed(&host, thread).await.unwrap();
    brain::revoke_auto(&host);
    assert!(brain::output_permit(&host, thread).is_err());
    assert!(brain::dispatch_fence(&host, thread).is_err());
    assert!(brain::held(&host).is_none());
    assert!(mapped_main(&host).is_none());
    brain::resume_auto(&host);
    drop(join);
    assert!(brain::output_still_valid(&host, thread).is_err());
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn automatic_install_converts_a_pending_discard_and_keeps_the_mapped_profile() {
    let dir = tempfile::tempdir().unwrap();
    let (host, old, installed) = fixture(dir.path()).await;
    write_journal(
        dir.path(),
        &JoinJournal {
            local_main: LocalMain::Discard {
                bot_id: old.bot_id.clone(),
            },
            main: Some(winner("remote", "goat")),
            enrolled: true,
            machine: Some("here".into()),
            ..Default::default()
        },
    )
    .unwrap();
    registry::update_bot(&host, &installed.bot_id, |b| b.role = BotRole::Main).unwrap();
    apply(&host, winner("here", installed.bot_id.as_str()));
    let previous = host.bot(&old.bot_id).unwrap();
    assert!(previous.archived_at.is_some());
    assert_eq!(previous.session_thread_id, old.session_thread_id);
    assert_eq!(local_main_bot(&host).unwrap().bot_id, installed.bot_id);
    assert_eq!(
        read_journal(dir.path()).unwrap().local_main,
        LocalMain::Kept
    );
    host.shutdown().await;
}

#[tokio::test]
async fn founding_desktop_retries_if_loading_profiles_preceded_election() {
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle, ControlPlaneMode};
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(
        dir.path().to_owned(),
        1,
        "test".into(),
        dir.path().display().to_string(),
    );
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.bot_services().pool_switch.set(true).unwrap();
    host.bot_services()
        .pool_on
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let mut cfg = ControlPlaneConfig::standalone(dir.path().to_owned(), "solo".into());
    cfg.mode = ControlPlaneMode::Auto;
    let cp = ControlPlaneHandle::start(cfg).await.unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    let node = cp.node().unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        while !node
            .read(|s| s.home.is_some() && s.entry_format_of(node.id()) >= 4)
            .await
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let path = dir.path().join("bots");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("unreadable.json"), b"broken").unwrap();
    assert!(reconcile_auto(&host).await.is_err());
    assert!(local_main_bot(&host).is_none());
    std::fs::remove_file(path.join("unreadable.json")).unwrap();
    reconcile_auto(&host).await.unwrap();
    let first = local_main_bot(&host).unwrap();
    reconcile_auto(&host).await.unwrap();
    assert_eq!(
        local_main_bot(&host).unwrap().session_thread_id,
        first.session_thread_id
    );
    host.shutdown().await;
}
