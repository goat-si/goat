//! Which tab a live view of a thread shows when one of its browsers is gone.

use super::super::tests::*;
use super::*;
use crate::screen::relay::fake::FakeDesktop;
use tempfile::TempDir;

/// A live view of "the thread's newest tab" skips a tab whose browser is gone and shows the newest one
/// that can still be reached.
#[tokio::test]
async fn the_newest_live_tab_is_one_whose_browser_can_be_reached() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let relay = make_relay(true);
    let port = FallbackTabPort::new(relay.clone(), Some(headless.clone()));
    let thread = ThreadId::new("t1");
    port.send(&thread, open_req("https://headless.test"), soon())
        .await;
    let desktop = FakeDesktop::attach(&relay, |_| {
        Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref("env:t1", "desk", 1)),
            value: None,
            truncated: false,
            receipt: None,
        })
    });
    port.send(&thread, open_req("https://desktop.test"), soon())
        .await;
    let newest = || {
        port.resolve_live_tab(&thread, None)
            .map(|tab| tab.tab_id.as_str().to_owned())
    };
    assert_eq!(newest().as_deref(), Some("desk"));
    relay.detach(desktop.seq);
    assert_eq!(newest().as_deref(), Some("tab-1"));
    // A tab asked for by its id is never swapped for another one.
    assert_eq!(port.resolve_live_tab(&thread, Some("desk")), None);
    headless.shutdown().await;
    assert_eq!(newest(), None);
}
