use super::*;
use goat2_contracts::{ThreadCard, ThreadKind, ThreadStatus};

#[test]
fn first_revision_after_negative_lookup_invalidates_the_stale_result() {
    let now = Instant::now();
    let mut policy = NoPrRechecks::default();
    let groups: Vec<_> = (0..8)
        .map(|n| (format!("branch-{n}"), Duration::ZERO))
        .collect();
    let selected = policy.select(now, &groups);
    assert_eq!(selected.len(), 4);
    let key = selected.iter().next().unwrap();
    assert!(policy.observe_revision(
        key,
        Some(("pushed-head".into(), Some("pushed-upstream".into())))
    ));
    assert!(
        policy
            .select(
                now + Duration::from_secs(1),
                &[(key.clone(), Duration::ZERO)]
            )
            .contains(key)
    );
}

#[test]
fn backfill_batches_preserve_linked_lifecycle_work() {
    let linked = vec![ThreadId::new("linked")];
    let pending = vec![ThreadId::new("settled")];
    let (backfill, lifecycle) = sweep_work(pending.clone(), linked.clone());
    assert_eq!(backfill, pending);
    assert_eq!(lifecycle, linked);
}

#[test]
fn child_completion_is_targeted_but_not_periodic() {
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.kind = ThreadKind::Worker;
    card.parent = Some(goat2_contracts::ParentRef {
        thread_id: ThreadId::new("parent"),
        by_item_id: goat2_contracts::ItemId::new("item"),
        wake_policy: Default::default(),
    });
    assert!(!is_periodic_card(&card));
    let mut before = SeenCard::of(&card);
    before.status = ThreadStatus::Running;
    let mut after = before.clone();
    after.status = ThreadStatus::Idle;
    assert_eq!(event_refresh(Some(&before), &after), Some(true));
    assert_eq!(event_refresh(Some(&after), &after), None);
}

#[test]
fn settled_backfill_drains_all_groups_in_bounded_batches() {
    let mut queue = BackfillQueue::default();
    for n in 0..11 {
        queue.insert(format!("branch-{n}"), ThreadId::new(format!("thread-{n}")));
    }
    let mut seen = HashSet::new();
    for expected in [4, 4, 3] {
        let batch = queue.take(4);
        assert_eq!(batch.len(), expected);
        for (key, _) in batch {
            assert!(seen.insert(key));
        }
    }
    assert_eq!(seen.len(), 11);
    assert!(queue.take(4).is_empty());
}

#[test]
fn revision_probe_budget_is_bounded_and_rotates() {
    let mut cursor = ProbeCursor::default();
    let keys: Vec<_> = (0..100).map(|n| format!("branch-{n:03}")).collect();
    let first = cursor.select(&keys);
    let second = cursor.select(&keys);
    assert!(first.len() <= 4);
    assert!(second.len() <= 4);
    assert!(first.iter().all(|key| !second.contains(key)));
}

#[tokio::test]
async fn slow_revision_probe_does_not_block_event_handling() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let sweep = spawn_sweep(async move {
        let _ = started_tx.send(());
        let _ = release_rx.await;
    });
    started_rx.await.unwrap();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(1);
    event_tx.send(7).await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .unwrap(),
        Some(7)
    );
    assert!(!sweep.is_finished());
    release_tx.send(()).unwrap();
    sweep.await.unwrap();
}

#[test]
fn no_pr_rechecks_are_bounded_idle_scaled_and_resettable() {
    let now = Instant::now();
    let mut policy = NoPrRechecks::default();
    let branches: Vec<_> = (0..20)
        .map(|n| (format!("branch-{n}"), Duration::ZERO))
        .collect();
    let first = policy.select(now, &branches);
    assert_eq!(first.len(), 4);
    let second = policy.select(now, &branches);
    assert_eq!(second.len(), 4);
    assert!(first.is_disjoint(&second));
    for _ in 0..3 {
        assert_eq!(policy.select(now, &branches).len(), 4);
    }
    assert!(
        policy
            .select(now + Duration::from_secs(29 * 60), &branches)
            .is_empty()
    );
    assert_eq!(
        policy
            .select(now + Duration::from_secs(30 * 60), &branches)
            .len(),
        4
    );
    let chosen = first.iter().next().unwrap();
    policy.reset(chosen);
    assert!(
        policy
            .select(
                now + Duration::from_secs(30 * 60 + 1),
                &[(chosen.clone(), Duration::ZERO)]
            )
            .contains(chosen)
    );
    assert_eq!(
        NoPrRechecks::delay(Duration::from_secs(24 * 60 * 60)),
        Duration::from_secs(2 * 60 * 60)
    );
    assert_eq!(
        NoPrRechecks::delay(Duration::from_secs(30 * 24 * 60 * 60)),
        Duration::from_secs(24 * 60 * 60)
    );
    let mut changed = NoPrRechecks::default();
    let key = "same-branch".to_owned();
    changed.observe_revision(&key, Some(("old".into(), Some("remote-old".into()))));
    assert!(
        changed
            .select(now, &[(key.clone(), Duration::ZERO)])
            .contains(&key)
    );
    changed.observe_revision(&key, Some(("old".into(), Some("remote-old".into()))));
    assert!(
        changed
            .select(
                now + Duration::from_secs(1),
                &[(key.clone(), Duration::ZERO)]
            )
            .is_empty()
    );
    changed.observe_revision(&key, Some(("new".into(), Some("remote-old".into()))));
    assert!(
        changed
            .select(
                now + Duration::from_secs(2),
                &[(key.clone(), Duration::ZERO)]
            )
            .contains(&key)
    );
    changed.observe_revision(&key, Some(("new".into(), Some("remote-new".into()))));
    assert!(
        changed
            .select(
                now + Duration::from_secs(3),
                &[(key.clone(), Duration::ZERO)]
            )
            .contains(&key)
    );
}

#[test]
fn periodic_sweeps_skip_workers_and_subagent_children() {
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.kind = ThreadKind::User;
    card.parent = None;
    assert!(is_periodic_card(&card));
    card.kind = ThreadKind::Worker;
    assert!(!is_periodic_card(&card));
    card.kind = ThreadKind::User;
    card.parent = Some(goat2_contracts::ParentRef {
        thread_id: ThreadId::new("parent"),
        by_item_id: goat2_contracts::ItemId::new("item"),
        wake_policy: Default::default(),
    });
    assert!(!is_periodic_card(&card));
}

#[test]
fn linked_fingerprint_reads_use_active_and_idle_cadence() {
    let now = Instant::now();
    let mut cadence = FingerprintCadence::default();
    let thread = ThreadId::new("thread");
    assert!(cadence.take_if_due(&thread, now, true));
    assert!(!cadence.take_if_due(&thread, now + Duration::from_secs(299), true));
    assert!(cadence.take_if_due(&thread, now + Duration::from_secs(300), true));
    assert!(!cadence.take_if_due(&thread, now + Duration::from_secs(300 + 899), false));
    assert!(cadence.take_if_due(&thread, now + Duration::from_secs(300 + 900), false));
    cadence.reset(&thread);
    assert!(cadence.take_if_due(&thread, now + Duration::from_secs(1201), false));
}
