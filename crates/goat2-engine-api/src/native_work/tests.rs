use std::time::Duration;

use goat2_contracts::{EngineDriver, RunId, TurnItemStatus};

use super::list::{NativeWorkList, apply_report};
use super::*;

fn update(list: &mut NativeWorkList, id: &str, title: &str) -> WorkChange {
    let new = NewWork {
        driver: EngineDriver::Codex,
        run_id: Some(RunId::new("run")),
    };
    let report = SubagentReport {
        turn_id: None,
        subagent_id: id.into(),
        status: TurnItemStatus::Running,
        title: Some(title.into()),
        progress: None,
        detail: None,
    };
    let clean = |text: &mut String| *text = text.replace("secret", "■");
    list.change(id, Some(new), "now", clean, |work| {
        apply_report(work, report, None)
    })
}

#[test]
fn a_list_changes_only_with_what_it_shows_and_stays_bounded() {
    let mut list = NativeWorkList::default();
    assert_eq!(update(&mut list, "a", "my secret"), WorkChange::Changed);
    assert_eq!(list.items()[0].title.as_deref(), Some("my ■"));
    assert_eq!(update(&mut list, "a", "my secret"), WorkChange::Same);
    assert_eq!(update(&mut list, &"i".repeat(257), "x"), WorkChange::Same);
    for i in 1..KEPT {
        assert_eq!(update(&mut list, &i.to_string(), "x"), WorkChange::Changed);
    }
    assert_eq!(update(&mut list, "more", "x"), WorkChange::Full);
    assert_eq!(update(&mut list, "a", "new"), WorkChange::Changed);
    assert_eq!(list.retain(|work| work.task_id == "a").len(), KEPT - 1);
}

#[tokio::test(start_paused = true)]
async fn a_feed_sends_at_once_then_waits_its_turn_and_never_holds_an_empty_list() {
    let mut list = NativeWorkList::default();
    let mut feed = NativeWorkFeed::default();
    let mut set = |feed: &mut NativeWorkFeed, title: &str| {
        update(&mut list, "a", title);
        feed.set(list.items().to_vec(), Vec::new());
    };
    set(&mut feed, "1");
    assert!(matches!(feed.next_send(false), NextSend::Now(_)));
    set(&mut feed, "2");
    let NextSend::Wait(wait) = feed.next_send(false) else {
        panic!("no wait");
    };
    assert_eq!(wait, LIVE_WORK_EVERY);
    // One timer is enough.
    set(&mut feed, "3");
    assert!(matches!(feed.next_send(false), NextSend::Nothing));
    tokio::time::advance(wait).await;
    let NextSend::Now(sent) = feed.next_send(true) else {
        panic!("not sent");
    };
    assert_eq!(sent.items[0].title.as_deref(), Some("3"));
    tokio::time::advance(Duration::from_millis(1)).await;
    feed.set(Vec::new(), vec!["a".into()]);
    assert!(matches!(feed.next_send(false), NextSend::Now(_)));
    assert!(matches!(feed.task("a"), NativeTaskState::Ended));
    assert!(matches!(feed.task("b"), NativeTaskState::Unknown));
    assert!(!feed.is_hot());
}
