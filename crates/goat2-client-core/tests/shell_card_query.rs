//! Indexed `CardIndexes` shell query/sort/paging and O(machines) `shell_summary` tests (10,000 cards, 100 machines).

use std::collections::BTreeSet;

use goat2_client_core::{
    CardIndexes, CardQueryCursor, CardQueryFilter, PRIORITY_FLAG_ACTIVE_OVERRIDE,
    PRIORITY_FLAG_NEEDS_YOU, PRIORITY_FLAG_PINNED, PRIORITY_FLAG_PROVIDER_WAIT,
    PRIORITY_FLAG_REMOTE_DELEGATED, PRIORITY_FLAG_RUNNING, PRIORITY_FLAG_UNREAD,
    PRIORITY_FLAG_WOKE, ShellCardKey, ShellCardRecord, card_child_sort_rank,
    effective_priority_flags,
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
        launcher_key: None,
        is_root: true,
        priority_flags: 0,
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

#[test]
fn card_indexes_roots_priority_launcher_paging_and_batched_pk_lookup() {
    let mut indexes = CardIndexes::new(None);
    let launcher_key = "env-hub:thr-goat2goat".to_owned();

    let mut cards = Vec::new();
    let quiet_root = ShellCardRecord {
        machine_id: "env-hub".into(),
        thread_id: "thr-goat2goat".into(),
        project_id: "proj-orch".into(),
        parent_thread_id: None,
        title: "GOAT2GOAT".into(),
        status: "idle".into(),
        running: false,
        needs_you: false,
        archived: false,
        updated_at_ms: 1_600_000_000_000,
        card_seq: 1,
        payload: Vec::new(),
        launcher_key: None,
        is_root: true,
        priority_flags: 0,
    };
    cards.push(quiet_root.clone());

    for i in 0..40usize {
        let flags = match i % 7 {
            0 => PRIORITY_FLAG_NEEDS_YOU,
            1 => PRIORITY_FLAG_RUNNING,
            2 => PRIORITY_FLAG_UNREAD,
            3 => PRIORITY_FLAG_PINNED,
            4 => PRIORITY_FLAG_ACTIVE_OVERRIDE,
            5 => PRIORITY_FLAG_PROVIDER_WAIT | PRIORITY_FLAG_WOKE,
            _ => 0,
        };
        cards.push(ShellCardRecord {
            machine_id: format!("env-{:02}", i % 4),
            thread_id: format!("thr-root-{i:03}"),
            project_id: format!("proj-{:02}", i % 2),
            parent_thread_id: None,
            title: format!("Root #{i}"),
            status: "idle".into(),
            running: (flags & PRIORITY_FLAG_RUNNING) != 0,
            needs_you: (flags & PRIORITY_FLAG_NEEDS_YOU) != 0,
            archived: false,
            updated_at_ms: 1_700_000_000_000 + (i as i64) * 1_000,
            card_seq: (i as u64) + 2,
            payload: Vec::new(),
            launcher_key: None,
            is_root: true,
            priority_flags: flags,
        });
    }

    for i in 0..100usize {
        let is_remote = i % 2 == 1;
        let base_flags = match i % 5 {
            // Dual-state (needs_you && running) counts in needs_you ONLY (exclusive of running/lift_running).
            0 => PRIORITY_FLAG_NEEDS_YOU | PRIORITY_FLAG_RUNNING,
            1 => PRIORITY_FLAG_RUNNING,
            2 => PRIORITY_FLAG_PROVIDER_WAIT,
            3 => PRIORITY_FLAG_UNREAD,
            _ => 0,
        };
        let flags = base_flags
            | if is_remote {
                PRIORITY_FLAG_REMOTE_DELEGATED
            } else {
                0
            };
        cards.push(ShellCardRecord {
            machine_id: if is_remote {
                "env-remote".into()
            } else {
                "env-hub".into()
            },
            thread_id: format!("thr-child-{i:03}"),
            project_id: "proj-orch".into(),
            parent_thread_id: None,
            title: format!("Child #{i}"),
            status: "idle".into(),
            running: (flags & PRIORITY_FLAG_RUNNING) != 0,
            needs_you: (flags & PRIORITY_FLAG_NEEDS_YOU) != 0,
            archived: false,
            updated_at_ms: 1_800_000_000_000 + (i as i64) * 1_000,
            card_seq: (i as u64) + 100,
            payload: Vec::new(),
            launcher_key: Some(launcher_key.clone()),
            is_root: false,
            priority_flags: flags,
        });
    }

    indexes.upsert_shell_cards(cards);

    // Root paging excludes all 100 newer folded children.
    let root_page = indexes.query_cards(
        &CardQueryFilter {
            archived: Some(false),
            root_only: Some(true),
            ..CardQueryFilter::default()
        },
        None,
        20,
    );
    assert_eq!(root_page.cards.len(), 20);
    assert!(root_page.has_more);
    assert!(root_page.cards.iter().all(|c| c.is_root));
    assert_eq!(
        root_page.next_cursor.as_ref().and_then(|c| c.sort_rank),
        None
    );

    // Launcher paging returns all 100 children in active-first rank order.
    let mut children = Vec::new();
    let mut cursor = None;
    loop {
        let page = indexes.query_cards(
            &CardQueryFilter {
                archived: Some(false),
                launcher_key: Some(launcher_key.clone()),
                ..CardQueryFilter::default()
            },
            cursor.as_ref(),
            17,
        );
        if page.has_more {
            assert!(
                page.next_cursor
                    .as_ref()
                    .and_then(|c| c.sort_rank)
                    .is_some()
            );
        }
        children.extend(page.cards);
        cursor = page.next_cursor;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(children.len(), 100);
    for pair in children.windows(2) {
        let ra = card_child_sort_rank(effective_priority_flags(
            pair[0].priority_flags,
            pair[0].needs_you,
            pair[0].running,
        ));
        let rb = card_child_sort_rank(effective_priority_flags(
            pair[1].priority_flags,
            pair[1].needs_you,
            pair[1].running,
        ));
        assert!(
            (
                ra,
                std::cmp::Reverse(pair[0].updated_at_ms),
                &pair[0].thread_id,
                &pair[0].machine_id
            ) < (
                rb,
                std::cmp::Reverse(pair[1].updated_at_ms),
                &pair[1].thread_id,
                &pair[1].machine_id
            )
        );
    }

    // Batched PK lookup retrieves quiet launcher root and deduplicates.
    let fetched = indexes.get_shell_cards(&[
        ShellCardKey {
            machine_id: "env-hub".into(),
            thread_id: "thr-goat2goat".into(),
        },
        ShellCardKey {
            machine_id: "env-hub".into(),
            thread_id: "thr-goat2goat".into(),
        },
    ]);
    assert_eq!(fetched, vec![quiet_root]);

    let summary = indexes.shell_summary();
    assert_eq!(summary.total_roots, 41);
    assert_eq!(summary.launchers.len(), 1);
    assert_eq!(summary.launchers[0].total_cards, 100);
    assert_eq!(summary.launchers[0].running_cards, 40);
    assert_eq!(summary.launchers[0].needs_you_cards, 20);
    assert_eq!(summary.launchers[0].unread_cards, 10);
    assert_eq!(summary.launchers[0].lift_running_cards, 20);
}
