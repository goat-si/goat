//! host_status.poolBrain and pool_primary_set (W2-Pool Step 3): who answers for the Pool's main bot, the
//! primary computer, the failover notice while the primary computer sleeps, the record's answers to a set, and
//! nothing at all with the Pool switch off.

use crate::bot::HostBots as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_contracts::{PoolFailoverNotice, PoolPrimaryResult};
use goat2_control::state::{PoolBrainLease, PoolRefusal, Response};

use super::*;
use crate::api::WsHost;
use crate::core::HostOptions;
use crate::stall::StallRecorder;

const NOW: u64 = 5_000_000;

fn lease(holder: &str, seq: u64, expires_at_ms: u64) -> PoolBrainLease {
    PoolBrainLease {
        holder_machine: holder.into(),
        holder_node: 1,
        lease_seq: seq,
        fence: 100 + seq,
        ttl_ms: 15_000,
        acquired_at_ms: expires_at_ms.saturating_sub(15_000),
        expires_at_ms,
        hand_back_to: None,
        pending_takeover: None,
    }
}

fn view(lease: Option<PoolBrainLease>, primary: Option<&str>) -> BrainView {
    BrainView {
        lease,
        primary: primary.map(str::to_owned),
    }
}

#[test]
fn the_primary_answering_shows_no_failover() {
    let v = view(Some(lease("m-home", 3, NOW + 10_000)), Some("m-home"));
    let status = brain_status(&v, None, "m-b", NOW).unwrap();
    assert_eq!(status.machine, "m-b");
    assert_eq!(status.primary_set, None, "Auto");
    assert_eq!(status.primary.as_deref(), Some("m-home"));
    assert_eq!(status.answering.as_deref(), Some("m-home"));
    assert_eq!(status.failover, None);
}

#[test]
fn a_stand_in_answering_while_the_primary_sleeps_is_a_failover() {
    let v = view(Some(lease("m-b", 4, NOW + 10_000)), Some("m-home"));
    let status = brain_status(&v, Some("m-home"), "m-b", NOW).unwrap();
    assert_eq!(status.primary_set.as_deref(), Some("m-home"));
    assert_eq!(status.answering.as_deref(), Some("m-b"));
    assert_eq!(
        status.failover,
        Some(PoolFailoverNotice {
            id: "m-home:4".into(),
            sleeping_machine: "m-home".into(),
            answered_by: Some("m-b".into()),
        })
    );
}

#[test]
fn a_lapsed_primary_with_nobody_answering_is_a_failover_without_a_stand_in() {
    let v = view(Some(lease("m-home", 3, NOW - 1)), Some("m-home"));
    let status = brain_status(&v, None, "m-b", NOW).unwrap();
    assert_eq!(status.answering, None);
    let failover = status.failover.unwrap();
    assert_eq!(failover.sleeping_machine, "m-home");
    assert_eq!(failover.answered_by, None);
    assert_eq!(failover.id, "m-home:3");
}

#[test]
fn a_primary_asking_the_brain_back_is_awake() {
    let mut l = lease("m-b", 5, NOW + 10_000);
    l.hand_back_to = Some("m-home".into());
    let status = brain_status(&view(Some(l), Some("m-home")), None, "m-b", NOW).unwrap();
    assert_eq!(
        status.failover, None,
        "the primary is back and asks for the brain"
    );
}

#[test]
fn a_new_lease_is_a_new_notice() {
    let first = brain_status(
        &view(Some(lease("m-b", 4, NOW + 10_000)), Some("m-home")),
        None,
        "m-b",
        NOW,
    )
    .unwrap();
    let second = brain_status(
        &view(Some(lease("m-c", 6, NOW + 10_000)), Some("m-home")),
        None,
        "m-b",
        NOW,
    )
    .unwrap();
    assert_ne!(
        first.failover.unwrap().id,
        second.failover.unwrap().id,
        "a dismissed notice does not hide the next failover"
    );
}

#[test]
fn no_lease_yet_is_no_failover_and_bad_ids_are_left_out() {
    let status = brain_status(&view(None, Some("m-home")), None, "m-b", NOW).unwrap();
    assert_eq!(
        status.failover, None,
        "nobody answered yet: the Pool is starting"
    );
    assert_eq!(status.answering, None);
    assert_eq!(
        brain_status(&view(None, None), None, "bad id", NOW),
        None,
        "this machine's id could not be sent"
    );
    let status = brain_status(&view(None, Some("bad id")), Some("bad id"), "m-b", NOW).unwrap();
    assert_eq!((status.primary, status.primary_set), (None, None));
}

#[test]
fn the_records_answers_to_a_set() {
    assert_eq!(
        primary_answer(Response::PoolPrimary {
            machine: Some("m-b".into())
        }),
        Ok(PoolPrimaryResult {
            primary_set: Some("m-b".into())
        })
    );
    assert_eq!(
        primary_answer(Response::PoolPrimary { machine: None }),
        Ok(PoolPrimaryResult { primary_set: None }),
        "Auto"
    );
    assert!(matches!(
        primary_answer(Response::PoolRefused {
            reason: PoolRefusal::Worker
        }),
        Err(PrimarySetError::Refused(m)) if m.contains("worker")
    ));
    assert!(matches!(
        primary_answer(Response::PoolRefused {
            reason: PoolRefusal::BadField
        }),
        Err(PrimarySetError::Refused(_))
    ));
    assert!(matches!(
        primary_answer(Response::Unsupported),
        Err(PrimarySetError::Retry(_))
    ));
}

#[test]
fn a_failover_shows_after_two_keeper_reads_in_a_row() {
    let asleep = brain_status(
        &view(Some(lease("m-b", 4, NOW + 10_000)), Some("m-home")),
        Some("m-home"),
        "m-b",
        NOW,
    );
    let mut seen = None;
    let first = confirm_failover(&mut seen, asleep.clone()).unwrap();
    assert_eq!(first.failover, None, "one read is not a failover yet");
    assert_eq!(
        first.answering.as_deref(),
        Some("m-b"),
        "the rest shows at once"
    );
    let second = confirm_failover(&mut seen, asleep.clone()).unwrap();
    assert_eq!(second.failover.unwrap().id, "m-home:4");
    // The new primary asked for the brain back (awake): gone at once, and a later notice needs two reads again.
    let mut back = lease("m-b", 4, NOW + 10_000);
    back.hand_back_to = Some("m-home".into());
    let awake = brain_status(
        &view(Some(back), Some("m-home")),
        Some("m-home"),
        "m-b",
        NOW,
    );
    assert_eq!(confirm_failover(&mut seen, awake).unwrap().failover, None);
    assert_eq!(seen, None);
    assert_eq!(confirm_failover(&mut seen, asleep).unwrap().failover, None);
}

/// A host whose start ran with the Pool switch off (GOAT2_POOL=0): these tests turn it on
/// themselves where they need it.
async fn open_host(dir: &Path) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.bot_services().pool_switch.set(false).unwrap();
    host.start(&[]).await.unwrap();
    host
}

#[tokio::test]
async fn host_status_carries_the_brain_only_with_the_switch_on() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let status = brain_status(
        &view(Some(lease("m-b", 4, NOW + 10_000)), Some("m-home")),
        None,
        "m-b",
        NOW,
    );
    let mut watch = <Host as WsHost>::watch_host_status(&host).unwrap();
    watch.borrow_and_update();
    assert!(set_brain(&host, status.clone()), "a new view is a change");
    assert!(
        watch.has_changed().unwrap(),
        "host_status subscribers are woken"
    );
    assert!(
        !set_brain(&host, status.clone()),
        "the same view is no change"
    );
    assert_eq!(
        <Host as WsHost>::host_status(&host).unwrap().pool_brain,
        None,
        "GOAT2_POOL=0: no poolBrain, so clients show nothing"
    );
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    assert_eq!(
        <Host as WsHost>::host_status(&host).unwrap().pool_brain,
        status
    );
    host.shutdown().await;
}

#[tokio::test]
async fn pool_primary_set_is_refused_with_the_switch_off_or_outside_a_pool() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    assert!(matches!(
        set_primary(&host, Some("m-b".into())).await,
        Err(PrimarySetError::Unavailable(m)) if m.contains("GOAT2_POOL")
    ));
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    assert!(matches!(
        set_primary(&host, None).await,
        Err(PrimarySetError::Unavailable(m)) if m.contains("not in a Pool")
    ));
    host.shutdown().await;
}
