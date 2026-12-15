use super::*;
use crate::rpc::{BoardWakeAuthority, BoardWakeCause};
use goat2_contracts::BoardWaiterId;

fn wake(waiter: &str, expires: u64) -> BoardPushWake {
    BoardPushWake::new(
        BoardId::new("brd_thr_owner"),
        ThreadId::new("thr_child"),
        BoardWakeCause::Waiter {
            waiter_id: BoardWaiterId::new(waiter),
            after_seq: 1,
        },
        expires,
        None,
    )
}

#[test]
fn outbox_keeps_a_wake_once_and_across_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = BoardWakeOutbox::at(dir.path());
    assert!(outbox.pending().unwrap().is_empty());
    assert!(outbox.enqueue("peer-b", wake("bwt_1", 10_000), 5).unwrap());
    assert!(!outbox.enqueue("peer-b", wake("bwt_1", 10_000), 6).unwrap());
    // Another handle (a restarted host) reads the same durable outbox.
    let reopened = BoardWakeOutbox::at(dir.path());
    let due = reopened.due(5).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].node, "peer-b");
    assert!(reopened.acked("w:thr_child:bwt_1").unwrap().is_some());
    assert!(outbox.pending().unwrap().is_empty());
    assert!(outbox.acked("w:thr_child:bwt_1").unwrap().is_none());
}

#[test]
fn retries_back_off_then_dead_letter_and_never_requeue() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = BoardWakeOutbox::at(dir.path());
    outbox
        .enqueue("peer-b", wake("bwt_1", u64::MAX), 0)
        .unwrap();
    assert_eq!(outbox.retry("w:thr_child:bwt_1", 100).unwrap(), None);
    assert!(outbox.due(100).unwrap().is_empty());
    assert_eq!(outbox.due(1_100).unwrap().len(), 1);
    let mut reason = None;
    for _ in 1..MAX_ATTEMPTS {
        reason = outbox.retry("w:thr_child:bwt_1", 2_000).unwrap();
    }
    assert_eq!(reason, Some(DeadReason::Attempts));
    assert!(outbox.pending().unwrap().is_empty());
    assert_eq!(outbox.dead().unwrap()[0].attempts, MAX_ATTEMPTS);
    assert!(
        !outbox
            .enqueue("peer-b", wake("bwt_1", u64::MAX), 3)
            .unwrap()
    );
}

#[test]
fn sweep_dead_letters_expired_and_revoked_wakes() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = BoardWakeOutbox::at(dir.path());
    outbox.enqueue("peer-b", wake("bwt_old", 50), 0).unwrap();
    outbox
        .enqueue("gone", wake("bwt_revoked", 10_000), 0)
        .unwrap();
    outbox
        .enqueue("peer-b", wake("bwt_live", 10_000), 0)
        .unwrap();
    let dead = outbox
        .sweep(100, |e| (e.node == "gone").then_some(DeadReason::Revoked))
        .unwrap();
    let reasons: Vec<_> = dead
        .iter()
        .map(|d| (d.wake.wake_id.as_str(), d.reason))
        .collect();
    assert!(reasons.contains(&("w:thr_child:bwt_old", DeadReason::Expired)));
    assert!(reasons.contains(&("w:thr_child:bwt_revoked", DeadReason::Revoked)));
    assert_eq!(outbox.pending().unwrap().len(), 1);
    let boards = BTreeSet::from([BoardId::new("brd_thr_owner")]);
    assert_eq!(outbox.export(&boards).unwrap().len(), 1);
    assert_eq!(outbox.release(&boards, 200).unwrap(), 1);
    assert_eq!(
        outbox.dead().unwrap().last().unwrap().reason,
        DeadReason::Superseded
    );
}

#[test]
fn receipts_dedupe_across_a_reopen_and_fence_older_authority() {
    let dir = tempfile::tempdir().unwrap();
    let receipts = BoardWakeReceipts::at(dir.path());
    let mut first = wake("bwt_1", 1_000);
    first.authority = Some(BoardWakeAuthority {
        scope: "hub:l".into(),
        generation: 2,
    });
    assert_eq!(receipts.check(&first).unwrap(), WakeAdmission::Fresh);
    receipts.record(&first, 10).unwrap();
    assert_eq!(
        BoardWakeReceipts::at(dir.path()).check(&first).unwrap(),
        WakeAdmission::Duplicate
    );
    let mut older = wake("bwt_2", 1_000);
    older.authority = Some(BoardWakeAuthority {
        scope: "hub:l".into(),
        generation: 1,
    });
    assert_eq!(receipts.check(&older).unwrap(), WakeAdmission::Stale);
    assert_eq!(
        receipts.check(&wake("bwt_2", 1_000)).unwrap(),
        WakeAdmission::Fresh
    );
    let threads = BTreeSet::from([ThreadId::new("thr_child")]);
    assert_eq!(receipts.export(&threads).unwrap().len(), 1);
}

#[test]
fn an_unreadable_file_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(BOARD_WAKE_DIR).join("outbox.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"{not json").unwrap();
    let outbox = BoardWakeOutbox::at(dir.path());
    assert!(outbox.enqueue("peer-b", wake("bwt_1", 10), 0).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"{not json");
    std::fs::write(&path, br#"{"v":2}"#).unwrap();
    assert!(outbox.pending().is_err());
}

#[test]
fn moved_receipts_follow_their_thread() {
    let from = ThreadId::new("thr_a");
    let to = ThreadId::new("thr_b");
    assert_eq!(
        rethread_wake_id("w:thr_a:bwt_1", &from, &to).as_deref(),
        Some("w:thr_b:bwt_1")
    );
    assert_eq!(rethread_wake_id("w:thr_ab:bwt_1", &from, &to), None);
}

#[test]
fn a_move_keeps_every_wake_or_none() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = BoardWakeOutbox::at(dir.path());
    let entry = |waiter: &str| OutboxEntry {
        node: "peer-b".into(),
        wake: wake(waiter, 10_000),
        attempts: 2,
        next_at_ms: 0,
        queued_at_ms: 0,
    };
    let mut broken = entry("bwt_broken");
    broken.wake.wake_id = "forged".into();
    assert!(outbox.import(vec![entry("bwt_1"), broken]).is_err());
    assert!(
        outbox.pending().unwrap().is_empty(),
        "nothing of a refused move is kept"
    );
    let many: Vec<_> = (0..=MAX_PENDING)
        .map(|i| entry(&format!("bwt_{i}")))
        .collect();
    assert!(outbox.import(many).is_err());
    assert!(outbox.pending().unwrap().is_empty());
    assert_eq!(outbox.import(vec![entry("bwt_1")]).unwrap(), 1);
    assert_eq!(
        outbox.import(vec![entry("bwt_1")]).unwrap(),
        0,
        "a replayed move adds nothing"
    );
}

#[test]
fn a_moved_wake_leaves_an_old_dead_letter_here() {
    let dir = tempfile::tempdir().unwrap();
    let outbox = BoardWakeOutbox::at(dir.path());
    outbox.enqueue("peer-b", wake("bwt_1", 10_000), 0).unwrap();
    outbox
        .dead_letter("w:thr_child:bwt_1", DeadReason::Refused, 1)
        .unwrap();
    let moved = OutboxEntry {
        node: "peer-b".into(),
        wake: wake("bwt_1", 10_000),
        attempts: 0,
        next_at_ms: 0,
        queued_at_ms: 0,
    };
    assert_eq!(outbox.import(vec![moved]).unwrap(), 1);
    assert_eq!(outbox.pending().unwrap().len(), 1);
    assert!(outbox.dead().unwrap().is_empty());
}
