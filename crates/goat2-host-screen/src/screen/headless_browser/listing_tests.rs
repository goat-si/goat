//! Headless tabs in the thread's tab list, and what a `tab_closed` refusal proves.

use super::tests::{make_relay, open_req, scripted_browser, soon, tab_ref};
use super::*;
use crate::screen::relay::{TabOwner, fake::FakeDesktop};
use goat2_contracts::screen_relay::{
    ScreenRelayThreadKey, ScreenRelayValue, ScreenTabController, ScreenTabEventKind,
};
use tempfile::TempDir;

fn thread() -> ThreadId {
    ThreadId::new("t")
}

fn open_ids(relay: &TabRelay) -> Vec<String> {
    let mut ids: Vec<String> = relay
        .watch_owners(&thread())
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
    ids
}

async fn open(port: &FallbackTabPort) -> ScreenTabRef {
    match port
        .send(&thread(), open_req("https://example.com"), soon())
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), ..
        }) => tab,
        other => panic!("expected an open tab, got {other:?}"),
    }
}

fn status(tab: &ScreenTabRef) -> ScreenTabRequest {
    ScreenTabRequest::Status {
        tab_ref: tab.clone(),
    }
}

#[tokio::test]
async fn headless_tabs_are_listed_and_closed() {
    let dir = TempDir::new().unwrap();
    let relay = make_relay(true);
    let port = FallbackTabPort::new(relay.clone(), Some(scripted_browser(&dir)));
    let (_, mut changes) = relay.watch_owners(&thread());
    let tab = open(&port).await;
    let listed = relay.watch_owners(&thread()).0;
    assert_eq!(listed.len(), 1, "an open headless tab is listed");
    assert_eq!(listed[0].tab_ref, tab);
    assert_eq!(listed[0].owner.as_str(), "agent");
    let close = ScreenTabRequest::Close {
        tab_ref: tab.clone(),
        by_person: None,
    };
    let _ = port.send(&thread(), close, soon()).await;
    assert_eq!(closed_ids(&mut changes), [tab.tab_id.as_str()]);
    assert!(open_ids(&relay).is_empty());
    port.shutdown().await;
}

#[tokio::test]
async fn a_headless_tab_that_closed_itself_leaves_the_list() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let relay = make_relay(true);
    let port = FallbackTabPort::new(relay.clone(), Some(headless.clone()));
    let (gone, kept) = (open(&port).await, open(&port).await);
    headless.scripted_drop_tab(gone.tab_id.as_str());
    let _ = port.send(&thread(), status(&gone), soon()).await;
    assert_eq!(open_ids(&relay), [kept.tab_id.as_str()]);
    port.shutdown().await;
}

#[tokio::test]
async fn listing_headless_tabs_adds_a_popup_and_drops_a_closed_one() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let relay = make_relay(true);
    let port = FallbackTabPort::new(relay.clone(), Some(headless.clone()));
    let first = open(&port).await;
    headless.scripted_drop_tab(first.tab_id.as_str());
    headless.scripted_add_tab("env:t", "popup-1");
    let _ = port
        .send(&thread(), ScreenTabRequest::ListTabs {}, soon())
        .await;
    assert_eq!(open_ids(&relay), ["popup-1"]);
    port.shutdown().await;
}

#[tokio::test]
async fn turning_agent_browser_access_off_or_stopping_the_browser_clears_headless_tabs() {
    let dir = TempDir::new().unwrap();
    let relay = make_relay(true);
    let port = Arc::new(FallbackTabPort::new(
        relay.clone(),
        Some(scripted_browser(&dir)),
    ));
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    port.install_browser_policy(rx);
    open(&port).await;
    assert_eq!(open_ids(&relay).len(), 1);
    tx.send_modify(|s| s.enable_agent_browser_access = false);
    port.apply_browser_policy().await;
    assert!(open_ids(&relay).is_empty(), "the policy closed the tab");
    tx.send_modify(|s| s.enable_agent_browser_access = true);
    open(&port).await;
    assert_eq!(open_ids(&relay).len(), 1);
    port.shutdown().await;
    assert!(
        open_ids(&relay).is_empty(),
        "a stopped browser holds no tab"
    );
}

#[tokio::test]
async fn a_headless_tab_is_never_looked_up_on_a_desktop_that_attached_later() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let relay = make_relay(true);
    let port = FallbackTabPort::new(relay.clone(), Some(headless.clone()));
    let tab = open(&port).await;
    let desktop = FakeDesktop::attach(&relay, |_| None);
    // A live view that lost the tab for a moment forgets where it was opened.
    port.forget_live_tab(&thread(), tab.tab_id.as_str());
    assert_eq!(
        port.resolve_live_tab(&thread(), Some(tab.tab_id.as_str())),
        Some(tab.clone())
    );
    let before = headless.scripted_calls();
    let _ = port.send(&thread(), status(&tab), soon()).await;
    assert_eq!(headless.scripted_calls(), before + 1);
    assert!(desktop.requests().is_empty(), "{:?}", desktop.requests());
    port.shutdown().await;
}

/// A desktop with one open tab whose live frame is refused `tab_closed`, and what it answers to ListTabs.
async fn after_a_refused_frame(listed: ScreenTabOutcome) -> Vec<String> {
    let relay = make_relay(true);
    let desktop = FakeDesktop::attach(&relay, move |request| {
        Some(match request {
            ScreenTabRequest::ListTabs {} => listed.clone(),
            _ => ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::TabClosed,
                receipt: None,
                diagnostic: None,
            },
        })
    });
    let tab = tab_ref("env:t", "tab-1", 1);
    assert!(relay.event_with_controller(
        desktop.seq,
        &ScreenRelayThreadKey::new("env:t").unwrap(),
        &tab,
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Agent),
    ));
    let port = FallbackTabPort::new(relay.clone(), None);
    let sent = port
        .send(
            &thread(),
            ScreenTabRequest::LiveFrame {
                tab_ref: tab,
                max_width: None,
                quality: None,
                allow_human_owner: None,
                frame_cap: None,
            },
            soon(),
        )
        .await;
    assert!(matches!(
        sent,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::TabClosed,
            ..
        })
    ));
    open_ids(&relay)
}

fn tabs_answer(ids: &[&str], truncated: bool) -> ScreenTabOutcome {
    let tabs: Vec<_> = ids.iter().map(|id| json!({"tabId": id})).collect();
    ScreenTabOutcome::Ok {
        tab_ref: None,
        value: ScreenRelayValue::new(json!({"tabs": tabs})),
        truncated,
        receipt: None,
    }
}

#[tokio::test]
async fn a_page_missing_for_a_moment_stays_listed() {
    assert_eq!(
        after_a_refused_frame(tabs_answer(&["tab-1"], false)).await,
        ["tab-1"]
    );
}

#[tokio::test]
async fn a_refused_tab_the_desktop_no_longer_lists_is_closed() {
    assert!(
        after_a_refused_frame(tabs_answer(&["other"], false))
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn an_answer_that_is_no_full_list_closes_nothing() {
    let refused = ScreenTabOutcome::Refused {
        reason: ScreenTabRefusalReason::Unavailable,
        receipt: None,
        diagnostic: None,
    };
    let shapeless = ScreenTabOutcome::Ok {
        tab_ref: None,
        value: ScreenRelayValue::new(json!({"tabs": [{"url": "https://example.com"}]})),
        truncated: false,
        receipt: None,
    };
    for answer in [refused, shapeless, tabs_answer(&[], true)] {
        assert_eq!(after_a_refused_frame(answer).await, ["tab-1"]);
    }
}
