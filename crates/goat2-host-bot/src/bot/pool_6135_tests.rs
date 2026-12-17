//! #6135: a committed Hub owner keeps answering across concurrent reads and renewals.
//! Loss of authority must still stop the write and explain which precondition failed.
use super::*;
use crate::bot::pool_brain as brain;
use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle, ControlPlaneMode};
use std::sync::atomic::{AtomicBool, Ordering};

async fn fresh_solo(dir: &Path) -> (Host, Arc<ControlPlaneHandle>) {
    let host = open_host_as(dir, Some(true), Some("first")).await;
    let cp = ControlPlaneHandle::start(ControlPlaneConfig {
        mode: ControlPlaneMode::Auto,
        ..ControlPlaneConfig::standalone(dir.to_owned(), "first".into())
    })
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    let node = cp.node().unwrap();
    eventually("committed solo Hub", || {
        node.try_read(|s| s.hub.as_ref().is_some_and(|h| h.ready())) == Some(true)
    })
    .await;
    eventually("solo Hub lease", || brain::held(&host).is_some()).await;
    (host, cp)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn probe_solo_lease_checks() {
    let dir = tempfile::tempdir().unwrap();
    let (host, cp) = fresh_solo(dir.path()).await;
    let member = create_member(&host, "Planner").await;
    let main = main_of(&host).unwrap();
    let node = cp.node().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let reader = {
        let stop = stop.clone();
        tokio::spawn(async move {
            let mut reads = 0;
            while !stop.load(Ordering::Relaxed) {
                let _ = node.read(|s| s.hub.clone()).await;
                let _ = node.status().await;
                reads += 1;
                tokio::task::yield_now().await;
            }
            reads
        })
    };
    let mut errors = Vec::new();
    for i in 0..100 {
        for thread in [&main.session_thread_id, &member.session_thread_id] {
            brain::set_permit(&host, thread, None);
            let check = brain::output_allowed(&host, thread)
                .await
                .and_then(|()| brain::output_still_valid(&host, thread))
                .and_then(|()| brain::dispatch_fence(&host, thread));
            match check {
                Ok(Some(fence)) if fence.machine == "first" && mapped_main(&host).is_some() => {}
                other => errors.push(format!("{i} {thread}: {other:?}")),
            }
        }
    }
    stop.store(true, Ordering::Relaxed);
    assert!(reader.await.unwrap() > 0);
    assert!(errors.is_empty(), "{} failures: {errors:#?}", errors.len());
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn probe_solo_overlapping_writes() {
    let dir = tempfile::tempdir().unwrap();
    let (host, cp) = fresh_solo(dir.path()).await;
    let member = create_member(&host, "Planner").await;
    let turn = host.bot_runtime().begin_bot_write(&host).await.unwrap();
    let other = host.bot_runtime().begin_bot_write(&host).await.unwrap();
    let r = other.finish(&host).await;
    assert!(r.is_ok(), "overlapping finish: {r:?}");
    talk_to(&host, &member, "sibling turn").await;
    assert!(said(&log(&host, &member), "sibling turn"));
    turn.finish(&host).await.unwrap();
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn renewal_leaves_headroom_and_never_extends_a_returned_permit() {
    let dir = tempfile::tempdir().unwrap();
    let (host, cp) = fresh_solo(dir.path()).await;
    let thread = main_of(&host).unwrap().session_thread_id;
    let node = cp.node().unwrap();
    let lease = node.read(|s| s.pool.brain_lease.clone().unwrap()).await;
    // The reported 100-second renewal gap still leaves enough time for a confirmation with margin.
    let budget =
        20 * brain::BRAIN_RENEW_EVERY + Duration::from_millis(brain::BRAIN_CHECK_MARGIN_MS);
    assert!(Duration::from_millis(lease.ttl_ms) > budget);
    brain::output_allowed(&host, &thread).await.unwrap();
    let permit = brain::output_permit(&host, &thread).unwrap().unwrap();
    assert_eq!(permit.fence, lease.fence);
    // Even if the Raft reply said live, its network delay eats into both deadlines.
    let sent = Instant::now();
    let reply = node
        .check_brain_fence("first", lease.fence, brain::BRAIN_CHECK_MARGIN_MS)
        .await
        .unwrap();
    let lagged = brain::permit_of(&reply, sent, 0).unwrap();
    let remaining = reply.lease.as_ref().unwrap().expires_at_ms
        - reply.checked_at_ms
        - brain::BRAIN_CHECK_MARGIN_MS;
    assert!(!lagged.valid_at(sent + Duration::from_millis(remaining), 0));
    assert!(!lagged.valid_at(sent, remaining));
    // A mixed-version renewal may shorten ttl_ms while retaining the later
    // expiry. The takeover wait uses that shorter TTL.
    let mut shorter = reply;
    shorter.lease.as_mut().unwrap().ttl_ms = brain::BRAIN_TTL_MS;
    let bounded = brain::permit_of(&shorter, sent, 0).unwrap();
    assert!(bounded.until_wall_ms <= brain::BRAIN_TTL_MS - brain::BRAIN_CHECK_MARGIN_MS);
    brain::keep_auto(&host, node).await;
    brain::output_allowed(&host, &thread).await.unwrap();
    assert_eq!(brain::output_permit(&host, &thread), Ok(Some(permit)));
    assert!(brain::expire_permit(&host, &thread));
    assert_eq!(
        brain::output_still_valid(&host, &thread),
        Err(brain::BrainRefusal::Expired)
    );
    assert!(brain::dispatch_fence(&host, &thread).is_err());
    brain::output_allowed(&host, &thread).await.unwrap();
    assert!(brain::output_still_valid(&host, &thread).is_ok());
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn restart_recovers_local_lease_without_waiting_for_join_or_the_next_tick() {
    let dir = tempfile::tempdir().unwrap();
    let (host, cp) = fresh_solo(dir.path()).await;
    let member = create_member(&host, "Planner").await;
    host.shutdown().await;
    cp.shutdown().await;
    drop((host, cp));

    let (host, cp) = fresh_solo(dir.path()).await;
    let thread = &member.session_thread_id;
    let join = host.bot_services().pool_join.lock().await;
    brain::set_held(&host, None);
    tokio::time::timeout(Duration::from_secs(5), brain::output_allowed(&host, thread))
        .await
        .expect("a write must not take pool_join recursively")
        .unwrap();
    assert!(brain::dispatch_fence(&host, thread).unwrap().is_some());
    drop(join);
    talk_to(&host, &member, "after restart").await;
    assert!(said(&log(&host, &member), "after restart"));
    host.shutdown().await;
    cp.shutdown().await;
}

pub(super) fn assert_reason(refusal: brain::BrainRefusal, reason: &str) {
    let detail = refusal.to_string();
    assert!(!detail.contains("asleep"), "{detail}");
    assert!(detail.contains(reason), "{detail}");
}

#[tokio::test]
async fn journal_freeze_and_worker_refusals_do_not_claim_the_owner_slept() {
    let dir = tempfile::tempdir().unwrap();
    let (host, cp) = fresh_solo(dir.path()).await;
    let thread = main_of(&host).unwrap().session_thread_id;
    let join = host.bot_services().pool_join.lock().await;
    let journal = read_journal(dir.path()).unwrap();
    brain::output_allowed(&host, &thread).await.unwrap();
    write_journal(
        dir.path(),
        &JoinJournal {
            enrolled: false,
            ..journal.clone()
        },
    )
    .unwrap();
    assert_reason(
        brain::output_allowed(&host, &thread).await.unwrap_err(),
        "journal",
    );
    assert!(brain::output_permit(&host, &thread).is_err());
    write_journal(dir.path(), &journal).unwrap();
    brain::output_allowed(&host, &thread).await.unwrap();
    brain::revoke_auto(&host);
    assert_reason(
        brain::output_allowed(&host, &thread).await.unwrap_err(),
        "frozen",
    );
    assert!(brain::held(&host).is_none());
    brain::resume_auto(&host);
    assert!(brain::output_still_valid(&host, &thread).is_err());
    let node = cp.node().unwrap();
    node.propose(Command::DesiredSet {
        key: goat2_control::state::pool_worker_key("first"),
        spec_json: "1".into(),
        expected: None,
    })
    .await
    .unwrap();
    assert!(node.read(|s| s.pool_is_worker("first")).await);
    assert_reason(
        brain::output_allowed(&host, &thread).await.unwrap_err(),
        "worker",
    );
    assert!(brain::held(&host).is_none());
    drop(join);
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn prepared_transfer_stops_local_and_peer_permits_even_with_a_live_lease() {
    use goat2_control::state::{HubCommand, HubTransfer};
    let (_dirs, hosts) = solo_hosts(&["first", "second"]).await;
    let other = &hosts["second"];
    let member = create_member(other, "Former member").await;
    let (locks, _) = crate::bot::auto_hub::tests::join_learners(&hosts).await;
    let owner = &hosts["first"];
    let node = owner.control_plane().node().unwrap();
    let thread = main_of(owner).unwrap().session_thread_id;
    brain::output_allowed(owner, &thread).await.unwrap();
    let fence = brain::dispatch_fence(owner, &thread).unwrap().unwrap();
    assert!(
        brain::verify_peer_fence(owner, "first", Some(&fence))
            .await
            .is_ok()
    );
    // The learner's old journal cannot override the applied remote owner.
    let learner = other.control_plane().node().unwrap();
    eventually("learner sees remote owner", || {
        learner.try_read(|s| s.hub.as_ref().is_some_and(|h| h.owner == "first")) == Some(true)
    })
    .await;
    assert_eq!(
        brain::output_allowed(other, &member.session_thread_id).await,
        Err(brain::BrainRefusal::NotHolder {
            holder: Some("first".into())
        })
    );
    let transfer = HubTransfer {
        generation: 1,
        roster_revision: 1,
        operation: "move".into(),
        source: "first".into(),
        target: "second".into(),
        pin: true,
    };
    assert!(matches!(
        node.propose(HubCommand::Prepare { transfer }.into())
            .await
            .unwrap()
            .1,
        Response::HubApplied { .. }
    ));
    assert!(
        node.read(|s| s.pool.brain_lease.as_ref().unwrap().live_at(node.now_ms()))
            .await
    );
    assert!(brain::output_still_valid(owner, &thread).is_err());
    assert!(
        brain::verify_peer_fence(owner, "first", Some(&fence))
            .await
            .is_err()
    );
    assert_reason(
        brain::output_allowed(owner, &thread).await.unwrap_err(),
        "transfer",
    );
    drop(locks);
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn solo_timer_can_claim_once_during_a_turn_without_a_replica() {
    let dir = tempfile::tempdir().unwrap();
    let (host, cp) = fresh_solo(dir.path()).await;
    let turn = host.bot_runtime().begin_bot_write(&host).await.unwrap();
    let mut claims = 0;
    host.bot_runtime()
        .claim_bot_timers(&host, &mut || claims += 1, &mut |_: &str| ())
        .await
        .unwrap();
    assert_eq!(claims, 1);
    turn.finish(&host).await.unwrap();
    host.shutdown().await;
    cp.shutdown().await;
}

/// A renewal that started before retirement can arrive after the same desktop
/// is admitted again. Exercise the actual grant with revocation at the reply boundary.
#[tokio::test]
async fn an_old_keeper_reply_cannot_reinstall_a_grant_across_revocation() {
    use brain::{BrainRecord, NodeBrain};
    use goat2_control::node::{BrainFence, FenceCheckError};

    struct Delayed<'a>(&'a Host, NodeBrain, ThreadId);
    impl BrainRecord for Delayed<'_> {
        async fn view(&self) -> brain::BrainView {
            self.1.view().await
        }

        async fn acquire(
            &self,
            machine: &str,
            node: u64,
            ttl_ms: u64,
            waited_ms: u64,
        ) -> Result<Response, String> {
            let answer = self.1.acquire(machine, node, ttl_ms, waited_ms).await?;
            assert!(matches!(answer, Response::PoolBrain { granted: true, .. }));
            // A lagging reply cannot invalidate a permit already confirmed on the same fence.
            brain::output_still_valid(self.0, &self.2).unwrap();
            brain::revoke_auto(self.0);
            brain::resume_auto(self.0);
            Ok(answer)
        }

        async fn check(
            &self,
            machine: &str,
            fence: u64,
            margin_ms: u64,
        ) -> Result<BrainFence, FenceCheckError> {
            self.1.check(machine, fence, margin_ms).await
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (host, cp) = fresh_solo(dir.path()).await;
    let join = host.bot_services().pool_join.lock().await;
    let node = cp.node().unwrap();
    let me = brain::BrainCtx {
        machine: "first".into(),
        node: node.id(),
        role: PoolRole::Desktop,
    };
    let thread = main_of(&host).unwrap().session_thread_id;
    brain::output_allowed(&host, &thread).await.unwrap();
    let record = Delayed(&host, NodeBrain(node), thread);
    let result = brain::keep_once(&host, &record, &me, brain::now_ms(), &Instant::now).await;
    assert!(result.is_err());
    assert!(brain::output_still_valid(&host, &record.2).is_err());
    assert!(brain::held(&host).is_none());
    drop(join);
    host.shutdown().await;
    cp.shutdown().await;
}
