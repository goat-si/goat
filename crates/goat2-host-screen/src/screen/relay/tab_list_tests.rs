//! The tab list a client replays: which tabs a returning desktop still has, headless tabs, and completeness.
use super::fake::{EPOCH, tab};
use super::*;
use std::time::Duration;

const NEXT_EPOCH: &str = "fedcba9876543210fedcba9876543210";

fn relay() -> Arc<TabRelay> {
    let relay = Arc::new(TabRelay::with_credential(new_credential()));
    relay.set_environment("env".into());
    relay
}

fn caps(tab_list: bool, tabs_listed: bool) -> DesktopCaps {
    DesktopCaps {
        guide: false,
        blocked_hosts: true,
        tabs_available: true,
        tab_list,
        tabs_listed,
        capture_redaction: false,
        field_writes: false,
        holds: false,
    }
}

fn attach(relay: &TabRelay, epoch: &str, tab_list: bool) -> u64 {
    relay.attach_desktop(
        ScreenRelayEpoch::new(epoch).unwrap(),
        Arc::new(|_, _| true),
        caps(tab_list, false),
    )
}

/// The end marker of the desktop's list, as its attach on the same connection carries it.
fn listed(relay: &TabRelay, seq: u64, epoch: &str) {
    assert!(relay.update_desktop(
        seq,
        &ScreenRelayEpoch::new(epoch).unwrap(),
        caps(true, true)
    ));
}

fn show(relay: &TabRelay, seq: u64, tab_id: &str) {
    assert!(relay.event_with_controller(
        seq,
        &ScreenRelayThreadKey::new("env:t").unwrap(),
        &tab("env:t", tab_id, 1),
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Agent),
    ));
}

fn open_ids(relay: &TabRelay) -> Vec<String> {
    let mut ids: Vec<String> = relay
        .watch_owners(&ThreadId::new("t"))
        .0
        .iter()
        .map(|entry| entry.tab_ref.tab_id.as_str().to_owned())
        .collect();
    ids.sort();
    ids
}

fn closed_ids(changes: &mut tokio::sync::broadcast::Receiver<TabOwner>) -> Vec<String> {
    let mut ids = Vec::new();
    while let Ok(record) = changes.try_recv() {
        if record.closed {
            ids.push(record.tab_ref.tab_id.as_str().to_owned());
        }
    }
    ids.sort();
    ids
}

#[test]
fn a_new_desktop_epoch_closes_tabs_of_the_old_one() {
    let relay = relay();
    let seq = attach(&relay, EPOCH, false);
    show(&relay, seq, "one");
    show(&relay, seq, "two");
    relay.detach(seq);
    let (_, mut changes) = relay.watch_owners(&ThreadId::new("t"));
    // GOAT was restarted: another desktop process, so none of the old one's tabs exist.
    attach(&relay, NEXT_EPOCH, false);
    assert_eq!(closed_ids(&mut changes), ["one", "two"]);
    assert!(open_ids(&relay).is_empty());
    assert!(relay.open_tabs().is_empty());
}

#[test]
fn a_new_desktop_replacing_an_attached_one_closes_its_tabs() {
    let relay = relay();
    let seq = attach(&relay, EPOCH, true);
    show(&relay, seq, "one");
    let (_, mut changes) = relay.watch_owners(&ThreadId::new("t"));
    attach(&relay, NEXT_EPOCH, true);
    assert_eq!(closed_ids(&mut changes), ["one"]);
}

#[test]
fn the_same_epoch_keeps_named_tabs_and_closes_the_rest() {
    let relay = relay();
    let seq = attach(&relay, EPOCH, true);
    for id in ["kept", "gone"] {
        show(&relay, seq, id);
    }
    listed(&relay, seq, EPOCH);
    relay.detach(seq);
    let (_, mut changes) = relay.watch_owners(&ThreadId::new("t"));
    let seq = attach(&relay, EPOCH, true);
    show(&relay, seq, "kept");
    assert_eq!(
        open_ids(&relay),
        ["gone", "kept"],
        "nothing closes before the end marker"
    );
    listed(&relay, seq, EPOCH);
    assert_eq!(closed_ids(&mut changes), ["gone"]);
    assert_eq!(open_ids(&relay), ["kept"]);
    // A tab opened later is not part of that list, and a repeated marker (any later capability update) closes nothing.
    show(&relay, seq, "later");
    listed(&relay, seq, EPOCH);
    assert_eq!(open_ids(&relay), ["kept", "later"]);
}

#[test]
fn an_older_desktop_that_lists_nothing_keeps_its_records() {
    let relay = relay();
    let seq = attach(&relay, EPOCH, false);
    show(&relay, seq, "one");
    relay.detach(seq);
    let seq = attach(&relay, EPOCH, false);
    // Its later capability updates are no list either.
    assert!(relay.update_desktop(
        seq,
        &ScreenRelayEpoch::new(EPOCH).unwrap(),
        caps(false, false)
    ));
    assert_eq!(open_ids(&relay), ["one"]);
}

#[test]
fn a_marker_from_a_replaced_connection_closes_nothing() {
    let relay = relay();
    let old = attach(&relay, EPOCH, true);
    show(&relay, old, "one");
    attach(&relay, EPOCH, true);
    assert!(!relay.update_desktop(
        old,
        &ScreenRelayEpoch::new(EPOCH).unwrap(),
        caps(true, true)
    ));
    assert_eq!(open_ids(&relay), ["one"]);
}

#[test]
fn a_desktop_that_goes_or_changes_leaves_headless_tabs_alone() {
    let relay = relay();
    let seq = attach(&relay, EPOCH, true);
    show(&relay, seq, "desktop");
    relay.headless_opened(&tab("env:t", "headless", 1));
    relay.detach(seq);
    let owner_of = |id: &str| {
        relay
            .watch_owners(&ThreadId::new("t"))
            .0
            .iter()
            .find(|entry| entry.tab_ref.tab_id.as_str() == id)
            .map(|entry| entry.owner.as_str().to_owned())
    };
    assert_eq!(owner_of("desktop").as_deref(), Some("unknown"));
    assert_eq!(owner_of("headless").as_deref(), Some("agent"));
    let seq = attach(&relay, NEXT_EPOCH, true);
    listed(&relay, seq, NEXT_EPOCH);
    assert_eq!(open_ids(&relay), ["headless"]);
    assert!(
        relay.open_tabs().is_empty(),
        "a desktop is never asked to close a headless tab"
    );
}

#[test]
fn a_closed_headless_tab_is_told_once_and_its_id_can_open_again() {
    let relay = relay();
    let (_, mut changes) = relay.watch_owners(&ThreadId::new("t"));
    let headless = tab("env:t", "headless", 1);
    relay.headless_opened(&headless);
    relay.tab_closed(&headless, false);
    relay.tab_closed(&headless, false);
    assert_eq!(closed_ids(&mut changes), ["headless"]);
    // A browser started again numbers its tabs from one.
    relay.headless_opened(&headless);
    assert_eq!(open_ids(&relay), ["headless"]);
}

#[tokio::test(start_paused = true)]
async fn the_list_is_complete_only_once_every_open_tab_is_known() {
    let relay = relay();
    let thread = ThreadId::new("t");
    let complete = |relay: &TabRelay| relay.watch_list(&thread).complete;
    assert!(
        !complete(&relay),
        "a desktop from before this host's start may still come back"
    );
    tokio::time::advance(Duration::from_secs(35)).await;
    assert!(
        !complete(&relay),
        "it waits up to 30 s between two attempts"
    );
    tokio::time::advance(Duration::from_secs(30)).await;
    assert!(complete(&relay), "a host without a desktop");
    let mut told = relay.list_changes();
    told.mark_unchanged();
    let seq = attach(&relay, EPOCH, true);
    assert!(!complete(&relay), "the desktop is still listing");
    show(&relay, seq, "one");
    listed(&relay, seq, EPOCH);
    assert!(complete(&relay));
    assert!(told.has_changed().unwrap(), "open subscriptions hear of it");
    relay.detach(seq);
    assert!(
        complete(&relay),
        "the records kept while it is away name every tab it had"
    );
    attach(&relay, NEXT_EPOCH, false);
    assert!(!complete(&relay), "an older desktop never lists its tabs");
}
