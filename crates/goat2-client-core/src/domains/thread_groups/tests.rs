use super::{GROUP_PAGE_SIZE, GroupFilter, GroupPage, GroupSheet};
use crate::indexes::{ShellCardKey, ShellCardRecord};

fn card(id: &str, updated_at_ms: i64) -> ShellCardRecord {
    ShellCardRecord {
        machine_id: "m1".into(),
        thread_id: id.into(),
        project_id: "p1".into(),
        parent_thread_id: Some("parent".into()),
        title: id.into(),
        status: "done".into(),
        running: false,
        needs_you: false,
        archived: false,
        updated_at_ms,
        card_seq: 1,
        payload: Vec::new(),
        launcher_key: Some("m1:parent".into()),
        is_root: false,
        priority_flags: 0,
    }
}

fn running(id: &str, updated_at_ms: i64) -> ShellCardRecord {
    ShellCardRecord {
        running: true,
        ..card(id, updated_at_ms)
    }
}

fn key(id: &str) -> ShellCardKey {
    ShellCardKey {
        machine_id: "m1".into(),
        thread_id: id.into(),
    }
}

fn page(cards: Vec<ShellCardRecord>, next: Option<&str>, remaining: u32) -> GroupPage {
    GroupPage {
        cards,
        next_cursor: next.map(str::to_owned),
        remaining,
    }
}

fn ids(sheet: &GroupSheet) -> Vec<&str> {
    sheet.visible().map(|c| c.thread_id.as_str()).collect()
}

#[test]
fn pages_of_25_follow_the_cursor_until_the_end() {
    let mut sheet = GroupSheet::new();
    let first = sheet.begin_load().expect("first page");
    assert_eq!(
        (first.cursor.as_deref(), first.limit),
        (None, GROUP_PAGE_SIZE)
    );
    assert_eq!(GROUP_PAGE_SIZE, 25);
    assert!(sheet.begin_load().is_none(), "one request at a time");

    let cards = (0..25)
        .map(|n| card(&format!("a{n:02}"), 100 - n))
        .collect();
    assert!(sheet.finish_load(first.token, page(cards, Some("c1"), 5)));
    assert_eq!((ids(&sheet).len(), sheet.remaining()), (25, 5));

    let second = sheet.begin_load().expect("second page");
    assert_eq!(second.cursor.as_deref(), Some("c1"));
    let cards = (0..5).map(|n| card(&format!("b{n}"), 10 - n)).collect();
    assert!(sheet.finish_load(second.token, page(cards, None, 0)));
    assert_eq!(ids(&sheet).len(), 30);
    assert!(!sheet.has_more());
    assert!(sheet.begin_load().is_none());
}

#[test]
fn a_failed_page_can_be_asked_for_again_with_the_same_cursor() {
    let mut sheet = GroupSheet::new();
    let first = sheet.begin_load().expect("first page");
    assert!(sheet.finish_load(first.token, page(vec![card("a", 1)], Some("c1"), 1)));
    let second = sheet.begin_load().expect("second page");
    assert!(sheet.fail_load(second.token));
    assert!(sheet.load_failed());
    let retry = sheet.begin_load().expect("retry");
    assert_eq!(retry.cursor.as_deref(), Some("c1"));
    assert!(!sheet.load_failed());
    assert_eq!(ids(&sheet), ["a"]);
}

#[test]
fn a_page_never_replaces_newer_live_state_or_brings_back_a_removed_thread() {
    let mut sheet = GroupSheet::new();
    let load = sheet.begin_load().expect("page");
    sheet.upsert(vec![ShellCardRecord {
        card_seq: 7,
        ..running("live", 50)
    }]);
    sheet.remove(&key("gone"));
    let stale = vec![card("live", 10), card("gone", 9), card("other", 8)];
    assert!(sheet.finish_load(load.token, page(stale, None, 0)));
    assert_eq!(ids(&sheet), ["live", "other"]);
    sheet.set_filter(GroupFilter::Running);
    assert_eq!(ids(&sheet), ["live"]);
}

#[test]
fn closing_frees_the_threads_and_ignores_the_answer_still_on_its_way() {
    let mut sheet = GroupSheet::new();
    sheet.upsert(vec![card("a", 1)]);
    let load = sheet.begin_load().expect("page");
    sheet.close();
    assert_eq!(sheet.loaded_count(), 0);
    assert!(!sheet.finish_load(load.token, page(vec![card("late", 1)], Some("c"), 9)));
    sheet.upsert(vec![card("b", 1)]);
    assert_eq!(sheet.loaded_count(), 0);
    assert!(sheet.begin_load().is_none());
}
