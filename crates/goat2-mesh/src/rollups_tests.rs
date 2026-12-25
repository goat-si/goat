use super::*;
use goat2_contracts::GroupKind;

fn row(key: &str, total: u32, seq: u64) -> GroupRollupSummary {
    GroupRollupSummary {
        group_key: key.into(),
        kind: GroupKind::Other,
        owner_thread_id: None,
        owner_node_id: None,
        owner_missing: false,
        bot_id: None,
        project_id: None,
        total,
        running: 0,
        needs_you: 0,
        failed_unread: 0,
        unread: 0,
        latest_activity_at: None,
        latest_seq: seq,
    }
}

fn frame(epoch: &str, seq: u64, reset: bool, rows: Vec<GroupRollupSummary>) -> RollupFrame {
    RollupFrame {
        epoch: Epoch::new(epoch),
        seq,
        reset,
        totals: GroupRollupCounts {
            total: rows.iter().map(|r| r.total).sum(),
            ..Default::default()
        },
        group_count: rows.len() as u32,
        rows,
        unread_pending: 0,
    }
}

#[test]
fn a_reader_gets_each_change_once_and_starts_over_with_a_new_epoch() {
    let mut held = None;
    assert!(!MachineRollups::apply(
        &mut held,
        frame("a", 1, false, vec![row("x", 1, 1)])
    ));
    assert!(MachineRollups::apply(
        &mut held,
        frame("a", 2, true, vec![row("x", 1, 1), row("y", 2, 2)])
    ));
    let first = held.as_ref().unwrap().since(0, 500, false);
    assert!(first.reset);
    assert_eq!(first.rows.len(), 2);
    assert!(
        held.as_ref()
            .unwrap()
            .since(first.at, 500, false)
            .rows
            .is_empty()
    );

    assert!(MachineRollups::apply(
        &mut held,
        frame("a", 3, false, vec![row("x", 0, 3)])
    ));
    let next = held.as_ref().unwrap().since(first.at, 500, false);
    assert!(!next.reset);
    assert_eq!(
        next.rows,
        vec![row("x", 0, 3)],
        "a removed group is told once"
    );

    // rows of the owner's next epoch wait for its reset
    assert!(!MachineRollups::apply(
        &mut held,
        frame("b", 9, false, vec![row("z", 5, 9)])
    ));
    assert!(MachineRollups::apply(
        &mut held,
        frame("b", 1, true, vec![row("z", 5, 1)])
    ));
    let over = held.as_ref().unwrap().since(next.at, 500, true);
    assert!(over.reset && over.stale);
    assert_eq!(
        (over.epoch, over.rows),
        (Epoch::new("b"), vec![row("z", 5, 1)])
    );
}

#[test]
fn a_bounded_read_goes_on_where_it_stopped() {
    let mut held = None;
    let rows = (0..25).map(|i| row(&format!("g{i}"), 1, i)).collect();
    MachineRollups::apply(&mut held, frame("a", 25, true, rows));
    let held = held.unwrap();
    let (mut at, mut seen) = (0, HashSet::new());
    loop {
        let got = held.since(at, 10, false);
        if got.rows.is_empty() {
            break;
        }
        at = got.at;
        seen.extend(got.rows.into_iter().map(|r| r.group_key));
    }
    assert_eq!(seen.len(), 25);
}

#[test]
fn only_the_newest_watched_threads_are_kept() {
    let mut watched = Watched::default();
    for i in 0..=MAX_WATCHED {
        watched.add(ThreadId::new(format!("t{i}")));
    }
    assert!(!watched.contains(&ThreadId::new("t0")));
    assert!(watched.contains(&ThreadId::new("t1")));
    assert_eq!(watched.iter().count(), MAX_WATCHED);
}

#[test]
fn a_thread_paged_in_again_is_watched_as_long_as_a_new_one() {
    let mut watched = Watched::default();
    for i in 0..MAX_WATCHED {
        watched.add(ThreadId::new(format!("t{i}")));
    }
    watched.add(ThreadId::new("t0"));
    watched.add(ThreadId::new("new"));
    assert!(watched.contains(&ThreadId::new("t0")));
    assert!(!watched.contains(&ThreadId::new("t1")));
}

#[test]
fn rows_under_an_owner_leave_out_empty_groups() {
    let mut held = None;
    let mut full = row("thread:a", 3, 1);
    full.owner_thread_id = Some("a".into());
    let mut empty = row("thread:b", 0, 2);
    empty.owner_thread_id = Some("b".into());
    MachineRollups::apply(&mut held, frame("e", 2, true, vec![full.clone(), empty]));
    let owners = ["a".into(), "b".into(), "c".into()];
    assert_eq!(held.unwrap().under(&owners), vec![full]);
}
