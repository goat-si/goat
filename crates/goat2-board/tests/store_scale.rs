//! F28: a board with 1,134 historical members, 6 active (then 32 stress-active) and 10,000 events keeps
//! posting O(1) and initial reads O(active + 200); reopening decodes only the journal tail.

mod common;

use common::*;
use goat2_board::AuthenticatedPrincipal;
use goat2_board::store::BoardStore;
use goat2_contracts::{BoardLeaveInput, BoardTrustPartition, ThreadId};

#[test]
fn f28_hot_paths_stay_bounded_at_scale() {
    let mut f = fixture();
    for i in 0..1_134 {
        let thread = ThreadId::new(format!("thr_hist_{i:04}"));
        f.store
            .add_child(&f.board, &thread, BoardTrustPartition::Personal)
            .unwrap();
        f.store
            .leave(
                &AuthenticatedPrincipal::personal_thread(thread),
                &BoardLeaveInput {
                    board_id: f.board.clone(),
                },
            )
            .unwrap();
    }
    let active: Vec<_> = (0..5)
        .map(|i| f.child(&format!("thr_active_{i}")))
        .collect();
    assert_eq!(
        f.store
            .summary(&f.board)
            .unwrap()
            .unwrap()
            .active_member_count,
        6
    );

    let posts_before = f.store.summary(&f.board).unwrap().unwrap().high_water;
    for i in 0..10_000u64 {
        if i % 2_000 == 0 {
            let stats = f.store.stats();
            f.post(&AuthenticatedPrincipal::Person, "tick", &format!("e{i}"))
                .unwrap();
            let after = f.store.stats();
            assert_eq!(
                after.events_scanned_for_reads, stats.events_scanned_for_reads,
                "post scanned events"
            );
            assert_eq!(
                after.members_visited, stats.members_visited,
                "post visited members"
            );
            assert_eq!(
                after.journal_records_decoded, stats.journal_records_decoded,
                "post decoded records"
            );
        } else {
            f.post(&AuthenticatedPrincipal::Person, "tick", &format!("e{i}"))
                .unwrap();
        }
    }
    let high_water = posts_before + 10_000;

    let stats = f.store.stats();
    let read = f.read_all(&active[0].0);
    assert_eq!(read.events.len(), 200);
    assert_eq!(read.high_water, high_water);
    let scanned = f.store.stats().events_scanned_for_reads - stats.events_scanned_for_reads;
    assert!(scanned <= 200, "initial read scanned {scanned}");

    for i in 5..31 {
        f.child(&format!("thr_stress_{i}"));
    }
    assert_eq!(
        f.store
            .summary(&f.board)
            .unwrap()
            .unwrap()
            .active_member_count,
        32
    );
    let owner = f.owner_caller();
    let stats = f.store.stats();
    let mut input = f.input(
        goat2_contracts::BoardEventKind::Instruction,
        "everyone",
        "all-1",
    );
    input.broadcast = true;
    let outcome = f.post_input(&owner, input).unwrap();
    assert_eq!(outcome.deliveries.len(), 31);
    let visited = f.store.stats().members_visited - stats.members_visited;
    assert!(visited <= 32, "broadcast visited {visited}");
    let stats = f.store.stats();
    let members = f
        .store
        .members(
            &owner,
            &goat2_contracts::BoardMembersInput {
                board_id: f.board.clone(),
                include_inactive: false,
            },
        )
        .unwrap();
    assert_eq!(members.members.len(), 32);
    assert_eq!(f.store.stats().members_visited - stats.members_visited, 32);

    f.store.flush().unwrap();
    f.post(&AuthenticatedPrincipal::Person, "tail", "tail-1")
        .unwrap();
    f.reopen();
    let stats = f.store.stats();
    let read = f.read_all(&active[1].0);
    assert_eq!(read.events.last().unwrap().text, "tail");
    let decoded = f.store.stats().journal_records_decoded - stats.journal_records_decoded;
    assert!(
        decoded <= 1_024 + 64 + 8,
        "reopen decoded {decoded} records"
    );
    let old = f.read_after(&active[1].0, 100).unwrap();
    assert_eq!(old.events.first().unwrap().seq, 101);
}
