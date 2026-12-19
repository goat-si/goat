//! Indexed `CardIndexes` shell query/sort/paging and O(machines) `shell_summary` tests (10,000 cards, 100 machines).

use std::collections::BTreeSet;

use goat2_client_core::{
    CardIndexes, CardQueryCursor, CardQueryFilter, ShellCardKey, ShellCardRecord,
};

fn make_card(machine_idx: usize, idx: usize) -> ShellCardRecord {
    let archived = (idx / 100) % 20 == 19;
    let needs_you = (idx / 100).is_multiple_of(20);
    let running = !archived && idx.is_multiple_of(7);
    ShellCardRecord {
        machine_id: format!("machine-{machine_idx:03}"),
        thread_id: format!("thr-{idx:05}"),
        project_id: format!("proj-{:02}", idx % 10),
        parent_thread_id: idx
            .is_multiple_of(11)
            .then(|| format!("parent-{:03}", idx % 25)),
        title: if idx.is_multiple_of(50) {
            format!("Urgent deploy #{idx} 배포")
        } else {
            format!("Task #{idx} on machine-{machine_idx:03}")
        },
        status: if running {
            "running".into()
        } else if needs_you {
            "waiting".into()
        } else {
            "idle".into()
        },
        running,
        needs_you,
        archived,
        updated_at_ms: 1_700_000_000_000 + (idx as i64) * 1_000,
        card_seq: idx as u64 + 1,
        payload: Vec::new(),
    }
}

#[test]
fn card_indexes_10k_paged_query_and_shell_summary_across_100_machines() {
    let mut indexes = CardIndexes::new(None);
    let mut cards = Vec::with_capacity(10_000);
    for i in 0..10_000 {
        cards.push(make_card(i % 100, i));
    }
    let changed = indexes.upsert_shell_cards(cards.clone());
    assert_eq!(changed, 10_000);

    // Re-upserting identical cards reports 0 changed rows.
    assert_eq!(indexes.upsert_shell_cards(cards[..200].to_vec()), 0);

    // Page through all active needs_you items in pages of 50 -> 100% recall across all 100 machines.
    let mut got = Vec::new();
    let mut cursor: Option<CardQueryCursor> = None;
    loop {
        let page = indexes.query_cards(
            &CardQueryFilter {
                archived: Some(false),
                needs_you: Some(true),
                ..CardQueryFilter::default()
            },
            cursor.as_ref(),
            50,
        );
        assert!(page.cards.len() <= 50);
        got.extend(page.cards);
        cursor = page.next_cursor;
        if !page.has_more {
            assert!(cursor.is_none());
            break;
        }
    }
    assert_eq!(got.len(), 500);
    let machines: BTreeSet<&str> = got.iter().map(|c| c.machine_id.as_str()).collect();
    assert_eq!(machines.len(), 100);
    // Strict deterministic order: updated_at_ms DESC, thread_id ASC, machine_id ASC.
    for pair in got.windows(2) {
        let a = &pair[0];
        let b = &pair[1];
        assert!(
            (
                std::cmp::Reverse(a.updated_at_ms),
                &a.thread_id,
                &a.machine_id
            ) < (
                std::cmp::Reverse(b.updated_at_ms),
                &b.thread_id,
                &b.machine_id
            )
        );
    }

    // Search + machine filter.
    let search_page = indexes.query_cards(
        &CardQueryFilter {
            machine_id: Some("machine-000".into()),
            archived: Some(false),
            search_query: Some("urgent 배포".into()),
            ..CardQueryFilter::default()
        },
        None,
        50,
    );
    assert!(!search_page.cards.is_empty());
    assert!(
        search_page
            .cards
            .iter()
            .all(|c| c.machine_id == "machine-000" && c.title.contains("배포"))
    );

    // O(machines) summary matches ground truth.
    let summary = indexes.shell_summary();
    assert_eq!(summary.machines.len(), 100);
    assert_eq!(summary.total_cards, 9_500);
    assert_eq!(summary.archived_cards, 500);
    assert_eq!(summary.total_needs_you, 500);

    // Remove a card and trim memory: counts update and remaining data is preserved.
    let removed = indexes.remove_shell_cards(&[ShellCardKey {
        machine_id: got[0].machine_id.clone(),
        thread_id: got[0].thread_id.clone(),
    }]);
    assert_eq!(removed, 1);
    indexes.shrink_to_fit();
    let after = indexes.shell_summary();
    assert_eq!(after.total_cards, 9_499);
    assert_eq!(after.total_needs_you, 499);
}
