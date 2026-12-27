//! The Pool on by default (`GOAT2_POOL` unset): a desktop with no control record keeps working
//! as before, and two desktops that already talk to their own main bots join a record that never
//! held Pool state: one keeps the main, the other archives its main bot whole, and the brain
//! holder's replica reaches it.

use super::*;
use crate::bot::pool::{JoinCtx, journal_path, reconcile};
use crate::bot::proactive::checkpoint::{ClaimDecision, claim_before_emit};
use goat2_contracts::BotRole;

/// The join over the same test record the brain and replica tests use.
impl crate::bot::pool::PoolRecord for Link {
    async fn propose(&self, cmd: Command) -> Result<Response, String> {
        // Let two joins interleave as two machines' proposals do.
        tokio::task::yield_now().await;
        Ok(self.shared.apply(cmd))
    }

    async fn main(&self) -> Option<MainRef> {
        let g = self.shared.state.lock().unwrap();
        g.1.pool.main.as_ref().map(|m| MainRef {
            bot_id: m.bot_id.clone(),
            machine: m.machine.clone(),
        })
    }

    async fn prepare(&self) -> Result<(), String> {
        Ok(())
    }

    async fn declare_no_main(&self, node: u64) -> Result<(), String> {
        self.shared.apply(Command::DesiredSet {
            key: goat2_control::state::pool_no_main_key(node),
            spec_json: "1".into(),
            expected: None,
        });
        Ok(())
    }

    async fn declare_worker(&self, machine: &str) -> Result<(), String> {
        self.shared.apply(Command::DesiredSet {
            key: goat2_control::state::pool_worker_key(machine),
            spec_json: "1".into(),
            expected: None,
        });
        Ok(())
    }
}

/// A desktop from before the Pool (no join journal, its own main bot) started by this build with
/// `GOAT2_POOL` unset, whatever the env of this test process says.
async fn upgraded_desk(machine: &'static str, shared: &Arc<Shared>) -> Desk {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    let unset = goat2_control::node::pool_switch_from(None);
    assert!(unset, "an unset GOAT2_POOL leaves the Pool on");
    host.bot_services().pool_switch.set(unset).unwrap();
    host.start(&[]).await.unwrap();
    assert!(
        host.bot_services().pool_on.load(Ordering::Relaxed),
        "host start turned the Pool on"
    );
    assert!(
        host.bot(&BotId::new("goat"))
            .is_some_and(|b| b.role == BotRole::Main),
        "a desktop from before the Pool has its own main bot"
    );
    Desk {
        machine,
        host,
        fake,
        link: Link::new(shared),
        dir,
    }
}

/// The person says `text` to the bot on `thread` and the answer reaches them. The host writes a run's
/// answer after the line that ends the run, so an ended run alone does not mean the answer is there.
async fn talk(desk: &Desk, thread: &ThreadId, key: &str, text: &str) {
    say(desk, thread, key, text).await;
    eventually("the run finished and its answer is written", || {
        let lines = desk.host.store().read_after(thread, 0).unwrap();
        let asked = lines.iter().position(
            |l| matches!(&l.event, LogEvent::InputAccepted(i) if i.client_request_id == key),
        );
        let ended = lines[asked.unwrap()..].iter().find_map(|l| match &l.event {
            LogEvent::RunFinished(r) => Some(r.run_id.clone()),
            _ => None,
        });
        ended.is_some()
            && lines
                .iter()
                .any(|l| matches!(&l.event, LogEvent::UserNotified(n) if n.run_id == ended))
    })
    .await;
}

fn join_ctx(machine: &str, node: u64, label: &str) -> JoinCtx {
    JoinCtx {
        machine: machine.into(),
        node,
        label: label.into(),
        pooled: true,
    }
}

/// With the Pool on and no control record, the main bot is never gated: its checks pass before
/// any gated tool ran on its thread (a wait wake, a proactive memory write), and proactive output
/// is claimed and emitted with nothing to replicate to.
#[tokio::test]
async fn a_desktop_without_a_control_record_works_as_before_with_the_pool_on() {
    let shared = Arc::new(Shared::default());
    let d = upgraded_desk("m-solo", &shared).await;
    let thread = the_main_bot(&d.host).session_thread_id;

    assert_eq!(pool_brain::output_still_valid(&d.host, &thread), Ok(()));
    assert!(matches!(
        pool_brain::output_permit(&d.host, &thread),
        Ok(None)
    ));
    assert!(matches!(
        pool_brain::dispatch_fence(&d.host, &thread),
        Ok(None)
    ));
    assert!(crate::bot::waits::wake_fence_valid(&d.host, &thread));

    let decision = claim_before_emit(
        &d.host,
        Some(&thread),
        "goat",
        "morning:goat:2026-12-12:08:30",
        &["cause:release".to_owned()],
        now_ms() as i64,
    )
    .await
    .unwrap();
    assert_eq!(
        decision,
        ClaimDecision::Claimed(vec!["cause:release".to_owned()])
    );
    assert_eq!(pool_brain::output_allowed(&d.host, &thread).await, Ok(()));
    assert!(!pool_brain::in_pool_now(&d.host).await);
    assert!(
        !journal_path(d.dir.path()).exists(),
        "no Pool file is written without a control record"
    );
    d.host.shutdown().await;
}

/// A desktop with no control record keeps no Pool timer: once the server installs a disabled
/// control plane (it can never become active in that process), the join ends at once and the brain
/// keeper after its first tick, holding no brain.
#[tokio::test]
async fn the_pool_tasks_end_on_a_machine_without_a_control_record() {
    let shared = Arc::new(Shared::default());
    let d = upgraded_desk("m-solo", &shared).await;
    assert!(
        d.host
            .control_plane_slot()
            .set(crate::control_plane::ControlPlaneHandle::disabled())
            .is_ok()
    );
    tokio::time::timeout(
        Duration::from_secs(10),
        crate::bot::pool::join_loop(d.host.clone()),
    )
    .await
    .expect("the join ends without a control record");
    tokio::time::timeout(
        pool_brain::BRAIN_RENEW_EVERY * 3,
        pool_brain::keep_loop(d.host.clone()),
    )
    .await
    .expect("the brain keeper ends without a control record");
    assert!(pool_brain::held(&d.host).is_none());
    d.host.shutdown().await;
}

/// A "not gated" decision recorded before this machine enrolled (no control plane installed yet,
/// or a record of one machine) no longer lets a write through once the join journal says it
/// enrolled: the next write needs a brain check.
#[tokio::test]
async fn a_not_gated_decision_from_before_the_join_enrolled_does_not_outlive_it() {
    let shared = Arc::new(Shared::default());
    let d = upgraded_desk("m-solo", &shared).await;
    let thread = the_main_bot(&d.host).session_thread_id;
    assert_eq!(pool_brain::output_allowed(&d.host, &thread).await, Ok(()));
    assert_eq!(pool_brain::output_still_valid(&d.host, &thread), Ok(()));
    write_journal(
        d.dir.path(),
        &JoinJournal {
            machine: Some("m-solo".into()),
            enrolled: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(matches!(
        pool_brain::output_still_valid(&d.host, &thread),
        Err(pool_brain::BrainRefusal::Unconfirmed(_))
    ));
    assert!(matches!(
        pool_brain::output_permit(&d.host, &thread),
        Err(pool_brain::BrainRefusal::Unconfirmed(_))
    ));
    assert!(matches!(
        pool_brain::dispatch_fence(&d.host, &thread),
        Err(pool_brain::BrainRefusal::Unconfirmed(_))
    ));
    d.host.shutdown().await;
}

/// Replica sync keeps one task per host: every keeper tick wakes the same worker, so a host that
/// runs for days tracks no new task per tick.
#[tokio::test]
async fn keeper_ticks_reuse_one_replication_task() {
    let shared = pool_record();
    let a = desk("m-a", &shared).await;
    let before = a.host.tracked_tasks();
    for _ in 0..20 {
        kick(&a.host);
        eventually("the replication step ended", || {
            !a.host
                .bot_services()
                .pool_sync_running
                .load(Ordering::SeqCst)
        })
        .await;
    }
    assert_eq!(
        a.host.tracked_tasks() - before,
        1,
        "twenty kicks track one replication task"
    );
    a.host.shutdown().await;
}

/// In a Pool the main bot's write still needs a brain check first: the fallback above is only
/// for a machine outside every Pool.
#[tokio::test]
async fn in_a_pool_a_write_with_no_brain_check_before_it_is_still_refused() {
    let shared = pool_record();
    let a = desk("m-a", &shared).await;
    let thread = the_main_bot(&a.host).session_thread_id;
    assert!(matches!(
        pool_brain::output_still_valid(&a.host, &thread),
        Err(pool_brain::BrainRefusal::Unconfirmed(_))
    ));
    assert!(matches!(
        pool_brain::output_permit(&a.host, &thread),
        Err(pool_brain::BrainRefusal::Unconfirmed(_))
    ));
    assert!(matches!(
        pool_brain::dispatch_fence(&a.host, &thread),
        Err(pool_brain::BrainRefusal::Unconfirmed(_))
    ));
    assert!(!crate::bot::waits::wake_fence_valid(&a.host, &thread));
    assert!(pool_brain::in_pool_now(&a.host).await);
    a.host.shutdown().await;
}

/// The upgrade: two desktops, each with its own conversation, start with the Pool on by default
/// and join a two-machine record that never held Pool state (formed by several voters: no
/// founder). The first claim keeps its main bot; the other desktop's main bot becomes
/// `GOAT archive (<machine>)` with every line of its conversation and its notes, and the brain
/// holder's replica of the Pool's main bot reaches it.
#[tokio::test]
async fn two_desktops_join_the_pool_by_default_and_lose_no_conversation() {
    let shared = Arc::new(Shared::default());
    shared.now.store(T0, Ordering::SeqCst);
    let a = upgraded_desk("m-a", &shared).await;
    let b = upgraded_desk("m-b", &shared).await;
    let a_thread = the_main_bot(&a.host).session_thread_id;
    let b_thread = the_main_bot(&b.host).session_thread_id;
    talk(&a, &a_thread, "a-1", "plan the release train").await;
    bot_said(&a, &a_thread, "The release train leaves on Friday.");
    talk(&b, &b_thread, "b-1", "book the flight to Busan").await;
    bot_said(&b, &b_thread, "Booked for Monday morning.");
    talk(&b, &b_thread, "b-2", "and a hotel near the beach").await;
    notes::append(
        &notes::notes_path(b.dir.path(), "goat"),
        "Jun flies to Busan on Monday",
        "2026-12-12",
        None,
        None,
    )
    .unwrap();
    let a_before = a.host.store().read_after(&a_thread, 0).unwrap();
    let b_before = b.host.store().read_after(&b_thread, 0).unwrap();
    assert!(shared.state.lock().unwrap().1.pool.is_empty());

    let report = reconcile(&a.host, &a.link, &join_ctx("m-a", 1, "studio"))
        .await
        .unwrap();
    assert_eq!(report.local_main, LocalMain::Kept);
    let report = reconcile(&b.host, &b.link, &join_ctx("m-b", 2, "travel"))
        .await
        .unwrap();
    let name = "GOAT archive (travel)";
    assert_eq!(
        report.local_main,
        LocalMain::Archived {
            bot_id: BotId::new("goat"),
            name: name.into(),
        }
    );
    let main = shared.state.lock().unwrap().1.pool.main.clone().unwrap();
    assert_eq!(
        (main.bot_id.as_str(), main.machine.as_str()),
        ("goat", "m-a")
    );

    // m-a's main bot is the Pool's, as it was.
    let a_main = the_main_bot(&a.host);
    assert_eq!(a_main.role, BotRole::Main);
    let a_after = a.host.store().read_after(&a_thread, 0).unwrap();
    assert_eq!(
        a_after.len(),
        a_before.len(),
        "the Pool's main bot is not touched"
    );

    // m-b's main bot is archived, never deleted: every line kept, one notice added.
    let archived = b
        .host
        .bot(&BotId::new("goat"))
        .expect("archived, not deleted");
    assert_eq!(archived.role, BotRole::Member);
    assert_eq!(archived.name, name);
    assert!(archived.archived_at.is_some());
    assert_eq!(archived.session_thread_id, b_thread);
    let b_after = b.host.store().read_after(&b_thread, 0).unwrap();
    assert_eq!(
        &b_after[..b_before.len()],
        &b_before[..],
        "every line of m-b's conversation is kept as it was"
    );
    let said: Vec<&str> = b_after
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::InputAccepted(i) => Some(i.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        said,
        vec!["book the flight to Busan", "and a hotel near the beach"]
    );
    let notices = b_after[b_before.len()..]
        .iter()
        .filter(|l| {
            matches!(&l.event, LogEvent::UserNotified(n) if n.text == crate::bot::pool::archive_notice(name))
        })
        .count();
    assert_eq!(notices, 1, "one notice says where the main bot went");
    assert!(notes_text(&b, "goat").contains("Jun flies to Busan on Monday"));
    assert!(
        b.host
            .bots_snapshot()
            .iter()
            .all(|bot| bot.role != BotRole::Main),
        "m-b makes no second main bot"
    );

    // m-b lost the claim: its archived bot's proactive output is not emitted without the Pool.
    let decision = claim_before_emit(
        &b.host,
        Some(&b_thread),
        "goat",
        "morning:goat:2026-12-12:08:30",
        &["cause:travel".to_owned()],
        now_ms() as i64,
    )
    .await
    .unwrap();
    assert!(
        matches!(decision, ClaimDecision::PoolNotPrimary(_)),
        "{decision:?}"
    );

    // m-a takes the brain; its replica of the Pool's main bot reaches m-b.
    assert!(matches!(
        tick(&a.host, &a.link, "m-a", 1, T0).await,
        MainRoute::TakeOver { .. }
    ));
    assert!(matches!(
        tick(&b.host, &b.link, "m-b", 2, T0 + 1).await,
        MainRoute::There { .. }
    ));
    let report = sync_once(
        &a.host,
        &Wire {
            from: "m-a",
            to: vec![&b],
        },
    )
    .await;
    assert_eq!(report.delivered, vec!["m-b".to_owned()], "{report:?}");
    let r = kept(&b);
    assert_eq!((r.bot_id.as_str(), r.machine.as_str()), ("goat", "m-a"));
    let person: Vec<&str> = r
        .conversation
        .iter()
        .filter(|m| m.role == PoolReplicaRole::Person)
        .map(|m| m.text.as_str())
        .collect();
    assert_eq!(person, vec!["plan the release train"]);
    let last = r.conversation.last().unwrap();
    assert_eq!(
        (last.role, last.text.as_str()),
        (PoolReplicaRole::Bot, "The release train leaves on Friday.")
    );
    assert!(
        r.conversation
            .iter()
            .all(|m| !m.text.contains("Busan") && !m.text.contains("hotel")),
        "m-b's archived conversation stays on m-b"
    );
    a.host.shutdown().await;
    b.host.shutdown().await;
}
