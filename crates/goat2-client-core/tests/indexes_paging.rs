//! Paging and summarizing a parent's child list without copying the whole list, and memory trims that change
//! nothing observable. On a real phone one parent listed 1,344 children, all copied on every read before.

use goat2_client_core::{
    CardIndexes, ChildCard, ChildCardsSummary, ClientCore, MAX_CHILD_CARDS_PAGE, StreamKind,
    StreamScope, TextAppendInput, ThreadKey,
};

fn child_of(parent: &str, id: &str) -> ChildCard {
    ChildCard {
        id: id.to_owned(),
        node_id: None,
        parent_thread_id: Some(parent.to_owned()),
        launched_by: None,
        title: id.to_owned(),
        status: "idle".to_owned(),
        active_run_id: None,
        active_run_started_at: None,
        latest_run_completed_at: None,
        latest_run_outcome: None,
        latest_answer_excerpt: String::new(),
        archived_at: None,
        fenced: false,
        needs_you_kind: None,
        open_asks: 0,
        provider_instance_id: "codex".to_owned(),
        model: "model".to_owned(),
    }
}

fn ids(cards: &[goat2_client_core::HeldCard]) -> Vec<String> {
    cards.iter().map(|held| held.card.id.clone()).collect()
}

fn indexes_with(parent: &str, n: usize) -> CardIndexes {
    let mut indexes = CardIndexes::new(None);
    indexes.record_cards(
        (0..n)
            .map(|i| child_of(parent, &format!("c{i:04}")))
            .collect(),
    );
    indexes
}

#[test]
fn pages_walk_the_whole_list_in_child_cards_order() {
    let indexes = indexes_with("p", 1_344);
    let whole = ids(&indexes.child_cards("p"));
    let mut paged = Vec::new();
    let mut after = None;
    let mut calls = 0;
    loop {
        let page = indexes.child_cards_page("p", after, 100);
        calls += 1;
        assert_eq!(page.total, 1_344);
        assert!(page.cards.len() <= 100);
        paged.extend(ids(&page.cards));
        match page.next_cursor {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert_eq!(paged, whole);
    assert_eq!(calls, 14);
}

#[test]
fn a_page_is_never_longer_than_the_cap_and_never_empty_by_request() {
    let indexes = indexes_with("p", 600);
    assert_eq!(
        indexes.child_cards_page("p", None, u32::MAX).cards.len(),
        MAX_CHILD_CARDS_PAGE as usize
    );
    assert_eq!(indexes.child_cards_page("p", None, 0).cards.len(), 1);
    let unknown = indexes.child_cards_page("nobody", None, 10);
    assert_eq!(
        (unknown.cards.len(), unknown.next_cursor, unknown.total),
        (0, None, 0)
    );
    // Exactly the cap: the last page reports no next cursor.
    let exact = indexes_with("q", 10);
    let page = exact.child_cards_page("q", None, 10);
    assert_eq!((page.cards.len(), page.next_cursor), (10, None));
}

#[test]
fn a_cursor_survives_cards_added_and_removed_between_pages() {
    let mut indexes = indexes_with("p", 10);
    let first = indexes.child_cards_page("p", None, 4);
    assert_eq!(ids(&first.cards), ["c0000", "c0001", "c0002", "c0003"]);
    // c0001 (already seen) and c0005 (not yet seen) go away; a new child arrives.
    indexes.remove_card("c0001", None);
    indexes.remove_card("c0005", None);
    indexes.record_cards(vec![child_of("p", "late")]);
    let mut rest = Vec::new();
    let mut after = first.next_cursor;
    while let Some(cursor) = after {
        let page = indexes.child_cards_page("p", Some(cursor), 4);
        rest.extend(ids(&page.cards));
        after = page.next_cursor;
    }
    assert_eq!(rest, ["c0004", "c0006", "c0007", "c0008", "c0009", "late"]);
}

#[test]
fn the_summary_counts_work_statuses_and_the_newest_activity() {
    let mut indexes = CardIndexes::new(None);
    let mut running = child_of("p", "run");
    running.status = "running".to_owned();
    running.active_run_id = Some("r1".to_owned());
    running.active_run_started_at = Some("2026-12-18T10:00:00.000Z".to_owned());
    let mut waiting = child_of("p", "ask");
    waiting.needs_you_kind = Some("approval".to_owned());
    let mut failed = child_of("p", "bad");
    failed.latest_run_outcome = Some("failed".to_owned());
    failed.latest_run_completed_at = Some("2026-12-18T11:30:00.000Z".to_owned());
    let mut done = child_of("p", "ok");
    done.latest_run_outcome = Some("completed".to_owned());
    done.latest_run_completed_at = Some("2026-12-18T09:00:00.000Z".to_owned());
    let other = child_of("elsewhere", "x");
    indexes.record_cards(vec![running, waiting, failed, done, other]);
    assert_eq!(
        indexes.child_cards_summary("p"),
        ChildCardsSummary {
            total: 4,
            running: 1,
            waiting: 1,
            failed: 1,
            done: 1,
            latest_activity_at: Some("2026-12-18T11:30:00.000Z".to_owned()),
        }
    );
    assert_eq!(
        indexes.child_cards_summary("nobody"),
        ChildCardsSummary::default()
    );
}

#[test]
fn index_shrink_changes_nothing_observable() {
    let mut indexes = indexes_with("p", 50);
    let before = (
        indexes.child_cards("p"),
        indexes.inspect(),
        indexes.has_pending_notifications(),
    );
    indexes.shrink_to_fit();
    let after = (
        indexes.child_cards("p"),
        indexes.inspect(),
        indexes.has_pending_notifications(),
    );
    assert_eq!(before, after);
}

#[test]
fn core_shrink_keeps_every_text_and_change() {
    let scope = StreamScope::thread(ThreadKey {
        account_generation: 1,
        environment_id: "env".to_owned(),
        machine_id: None,
        thread_id: "t".to_owned(),
    });
    let mut core = ClientCore::new();
    core.open_scope(&scope);
    // Long streamed text, then a tail cut, leaves dropped bytes at the front of the buffer.
    let chunk = "x".repeat(4_096);
    let mut offset = 0u64;
    for _ in 0..64 {
        let outcome = core.apply_text_append(
            &scope,
            &TextAppendInput {
                source_thread: "t".to_owned(),
                item_id: "item".to_owned(),
                offset,
                text: chunk.clone(),
                replace: false,
                stream_kind: Some(StreamKind::CommandOutput),
            },
        );
        assert_ne!(outcome, goat2_client_core::AppendOutcome::Ignored);
        offset += chunk.len() as u64;
    }
    let texts = core.texts(&scope, "t");
    let outputs = core.tool_outputs(&scope, "t");
    let pending = core.pending_changes();
    core.shrink_to_fit();
    assert_eq!(core.texts(&scope, "t"), texts);
    assert_eq!(core.tool_outputs(&scope, "t"), outputs);
    assert_eq!(core.pending_changes(), pending);
    // Appends after the shrink continue at the same offsets.
    let outcome = core.apply_text_append(
        &scope,
        &TextAppendInput {
            source_thread: "t".to_owned(),
            item_id: "item".to_owned(),
            offset,
            text: "tail".to_owned(),
            replace: false,
            stream_kind: Some(StreamKind::CommandOutput),
        },
    );
    assert_ne!(outcome, goat2_client_core::AppendOutcome::Ignored);
    let after = core.tool_outputs(&scope, "t");
    assert!(
        after.iter().any(|output| output.text.ends_with("xtail")),
        "{:?}",
        after.len()
    );
}

#[test]
fn the_newest_activity_compares_fractional_seconds_by_time() {
    let mut indexes = CardIndexes::new(None);
    let mut whole = child_of("p", "whole");
    whole.latest_run_completed_at = Some("2026-12-18T10:00:00Z".to_owned());
    let mut later = child_of("p", "later");
    later.latest_run_completed_at = Some("2026-12-18T10:00:00.5Z".to_owned());
    let mut earlier = child_of("p", "earlier");
    earlier.latest_run_completed_at = Some("2026-12-18T09:59:59.999Z".to_owned());
    indexes.record_cards(vec![whole, later, earlier]);
    assert_eq!(
        indexes
            .child_cards_summary("p")
            .latest_activity_at
            .as_deref(),
        Some("2026-12-18T10:00:00.5Z")
    );
}

#[test]
fn a_card_moved_into_the_list_is_told_so_the_reader_starts_over() {
    // A card recorded early under another parent, then moved here after the reader's first page.
    let mut indexes = CardIndexes::new(None);
    indexes.record_cards(vec![child_of("other", "moved")]);
    indexes.record_cards((0..6).map(|i| child_of("p", &format!("c{i}"))).collect());
    let first = indexes.child_cards_page("p", None, 3);
    assert_eq!(first.cards.len(), 3);
    indexes.drain_notifications();
    indexes.record_cards(vec![child_of("p", "moved")]);
    let told = indexes.drain_notifications();
    assert!(
        told.child_lists
            .contains(&goat2_client_core::indexes::child_list_key("p"))
    );
    let mut all = Vec::new();
    let mut after = None;
    loop {
        let page = indexes.child_cards_page("p", after, 3);
        all.extend(ids(&page.cards));
        match page.next_cursor {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert!(all.contains(&"moved".to_owned()));
    assert_eq!(all.len(), 7);
}
