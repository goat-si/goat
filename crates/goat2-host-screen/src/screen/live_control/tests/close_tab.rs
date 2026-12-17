//! A person closes a browser tab from a live view (`live_view_close_tab`, close.rs).

use super::*;
use std::collections::HashMap as Map;

/// A browser holding open tabs of thread "t-1" (by id, with their generation). Like the desktop and
/// the headless browser, it refuses to close a tab a live-view takeover holds.
struct ClosingPort {
    open: Mutex<Map<String, u64>>,
    /// Known tabs whose browser is unreachable now.
    unreachable: Mutex<Vec<String>>,
    /// Answer the next Close with StaleGeneration and give the tab a new generation.
    stale_once: AtomicBool,
    /// Tabs a person's takeover holds (HumanTakeControl until HumanReleaseControl).
    held: Mutex<Vec<String>>,
    sent: Mutex<Vec<ScreenTabRequest>>,
    /// Run once at the given lookup of a tab (counting from 1), as if another path acted right then.
    on_lookup: Mutex<Option<(usize, LookupHook)>>,
    lookups: std::sync::atomic::AtomicUsize,
    /// Leave every Close unanswered, as a relay request not yet written or a backend op waiting
    /// its turn; `close_started` wakes when one arrives and `close_dropped` records it was dropped.
    hold_close: AtomicBool,
    close_started: tokio::sync::Notify,
    close_dropped: Arc<AtomicBool>,
}

/// What a test runs at one lookup of a tab.
type LookupHook = Box<dyn FnOnce() + Send>;

struct DropFlag(Arc<AtomicBool>);
impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl ClosingPort {
    fn new(tabs: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            open: Mutex::new(tabs.iter().map(|t| ((*t).to_owned(), 1)).collect()),
            unreachable: Mutex::new(Vec::new()),
            stale_once: AtomicBool::new(false),
            held: Mutex::new(Vec::new()),
            sent: Mutex::new(Vec::new()),
            on_lookup: Mutex::new(None),
            lookups: std::sync::atomic::AtomicUsize::new(0),
            hold_close: AtomicBool::new(false),
            close_started: tokio::sync::Notify::new(),
            close_dropped: Arc::new(AtomicBool::new(false)),
        })
    }
    fn closes(&self) -> Vec<ScreenTabRef> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter_map(|r| match r {
                ScreenTabRequest::Close { tab_ref } => Some(tab_ref.clone()),
                _ => None,
            })
            .collect()
    }
    fn ops(&self) -> Vec<&'static str> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .map(|r| match r {
                ScreenTabRequest::HumanTakeControl { .. } => "take",
                ScreenTabRequest::HumanReleaseControl { .. } => "release",
                ScreenTabRequest::Close { .. } => "close",
                _ => "other",
            })
            .collect()
    }
}

fn tab(id: &str, generation: u64) -> ScreenTabRef {
    ScreenTabRef {
        thread_id: ThreadId::new("env:t-1"),
        tab_id: ScreenRelayTabId::new(id).unwrap(),
        generation,
    }
}

fn refused(reason: ScreenTabRefusalReason) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Refused {
        reason,
        receipt: None,
    })
}

#[async_trait]
impl BrowserLiveFramePort for ClosingPort {
    fn enabled(&self) -> bool {
        true
    }
    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("env:{}", thread_id.as_str()))
    }
    fn resolve_live_tab(
        &self,
        _thread_id: &ThreadId,
        tab_id: Option<&str>,
    ) -> Option<ScreenTabRef> {
        let wanted = tab_id?;
        let count = self.lookups.fetch_add(1, Ordering::SeqCst) + 1;
        let hook = {
            let mut slot = self.on_lookup.lock().unwrap();
            match slot.take() {
                Some((at, run)) if at == count => Some(run),
                other => {
                    *slot = other;
                    None
                }
            }
        };
        if let Some(run) = hook {
            run();
        }
        let generation = *self.open.lock().unwrap().get(wanted)?;
        Some(tab(wanted, generation))
    }
    fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}
    fn holds_unreachable_tab(&self, _thread_id: &ThreadId, tab_id: &str) -> bool {
        self.unreachable.lock().unwrap().iter().any(|t| t == tab_id)
    }
    async fn send_live_frame(
        &self,
        _thread_id: &ThreadId,
        request: ScreenTabRequest,
        _deadline: Instant,
    ) -> TabSend {
        self.sent.lock().unwrap().push(request.clone());
        match &request {
            ScreenTabRequest::HumanTakeControl { tab_ref } => {
                self.held
                    .lock()
                    .unwrap()
                    .push(tab_ref.tab_id.as_str().to_owned());
            }
            ScreenTabRequest::HumanReleaseControl { tab_ref } => {
                self.held
                    .lock()
                    .unwrap()
                    .retain(|t| t != tab_ref.tab_id.as_str());
            }
            ScreenTabRequest::Close { .. } if self.hold_close.load(Ordering::SeqCst) => {
                let _dropped = DropFlag(self.close_dropped.clone());
                self.close_started.notify_one();
                std::future::pending::<()>().await;
            }
            ScreenTabRequest::Close { tab_ref } => {
                if self
                    .held
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|t| t == tab_ref.tab_id.as_str())
                {
                    return refused(ScreenTabRefusalReason::UserInControl);
                }
                let mut open = self.open.lock().unwrap();
                let Some(generation) = open.get_mut(tab_ref.tab_id.as_str()) else {
                    return refused(ScreenTabRefusalReason::TabClosed);
                };
                if self.stale_once.swap(false, Ordering::SeqCst)
                    || *generation != tab_ref.generation
                {
                    *generation += 1;
                    return refused(ScreenTabRefusalReason::StaleGeneration);
                }
                open.remove(tab_ref.tab_id.as_str());
            }
            _ => {}
        }
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(json!({})),
            receipt: None,
            truncated: false,
        })
    }
}

const ALLOWED: &(dyn Fn() -> bool + Send + Sync) = &|| true;

async fn close(
    hub: &Arc<BrowserLiveFramesHub>,
    tab_id: &str,
    remote: bool,
) -> Result<LiveTabClose, LiveViewControlError> {
    hub.close_tab_as(LiveCloseTabRequest {
        thread_id: &ThreadId::new("t-1"),
        tab_id,
        remote,
        still_allowed: ALLOWED,
    })
    .await
}

#[tokio::test]
async fn closing_a_tab_closes_it_in_its_browser_and_ends_control_of_it() {
    let port = ClosingPort::new(&["tab-1", "tab-2"]);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-1");
    let revoked: Arc<Mutex<Vec<LiveViewControlState>>> = Arc::default();
    let seen = revoked.clone();
    let conn = hub.alloc_control_conn_id();
    hub.take_control(
        conn,
        Arc::new(AtomicBool::new(true)),
        &tid,
        Some("tab-1"),
        Some(Arc::new(move |state| seen.lock().unwrap().push(state))),
    )
    .await
    .expect("take");

    // The person's own takeover would make the browser refuse the close: it ends first.
    let closed = close(&hub, "tab-1", false).await.expect("close");
    assert_eq!(closed, LiveTabClose::Closed);
    assert_eq!(port.ops(), ["take", "release", "close"]);
    assert_eq!(port.closes(), [tab("tab-1", 1)]);
    assert!(!port.open.lock().unwrap().contains_key("tab-1"));
    assert!(
        port.open.lock().unwrap().contains_key("tab-2"),
        "the other tab stays"
    );
    let revoked = revoked.lock().unwrap().clone();
    assert_eq!(revoked.len(), 1, "the control lease on the closed tab ends");
    assert_eq!(revoked[0].controller, LiveViewController::None);
    assert!(!hub.is_human_takeover(&tid, "tab-1"));

    // Closing it again (another window, a retry) sends nothing and is ok.
    let again = close(&hub, "tab-1", false).await.expect("again");
    assert_eq!(again, LiveTabClose::AlreadyGone);
    assert_eq!(port.closes().len(), 1);
}

#[tokio::test]
async fn a_tab_that_moved_on_while_closing_is_closed_at_its_new_generation() {
    let port = ClosingPort::new(&["tab-1"]);
    port.stale_once.store(true, Ordering::SeqCst);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let closed = close(&hub, "tab-1", false).await.expect("close");
    assert_eq!(closed, LiveTabClose::Closed);
    assert_eq!(port.closes(), [tab("tab-1", 1), tab("tab-1", 2)]);
    assert!(port.open.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_tab_on_an_unreachable_browser_is_not_reported_closed() {
    let port = ClosingPort::new(&[]);
    port.unreachable.lock().unwrap().push("tab-1".into());
    let hub = BrowserLiveFramesHub::new(port.clone());
    let err = close(&hub, "tab-1", false).await.unwrap_err();
    assert_eq!(err.code, "not_available");
    assert!(port.closes().is_empty());
}

#[tokio::test]
async fn a_paused_remote_viewer_cannot_close_but_the_person_here_can() {
    let port = ClosingPort::new(&["tab-1"]);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-1");
    let phone = hub.alloc_control_conn_id();
    hub.take_control_remote(
        phone,
        Arc::new(AtomicBool::new(true)),
        &tid,
        Some("tab-1"),
        None,
        LiveViewRemoteViewer::Phone,
    )
    .await
    .expect("phone take");
    hub.set_remote_paused(true).await;
    let err = close(&hub, "tab-1", true).await.unwrap_err();
    assert_eq!(err.code, "live_view_paused");
    assert!(port.closes().is_empty());
    let closed = close(&hub, "tab-1", false).await.expect("local close");
    assert_eq!(closed, LiveTabClose::Closed);
}

#[tokio::test]
async fn access_that_ends_while_the_close_waits_for_its_tab_sends_nothing() {
    let port = ClosingPort::new(&["tab-1"]);
    let hub = BrowserLiveFramesHub::new(port.clone());
    // Another operation on the tab (a take, an input, a navigation) holds its lock.
    let lock = hub.control_tab_lock(&("t-1".to_owned(), "tab-1".to_owned()));
    let busy = lock.clone().lock_owned().await;
    let allowed = Arc::new(AtomicBool::new(true));
    let (closing_hub, flag) = (hub.clone(), allowed.clone());
    let closing = tokio::spawn(async move {
        let still_allowed = move || flag.load(Ordering::SeqCst);
        closing_hub
            .close_tab_as(LiveCloseTabRequest {
                thread_id: &ThreadId::new("t-1"),
                tab_id: "tab-1",
                remote: true,
                still_allowed: &still_allowed,
            })
            .await
    });
    // Wait until the close passed its first checks and waits for the tab's lock (it holds the lock's
    // Arc next to this test's and the busy guard's).
    for _ in 0..1000 {
        if Arc::strong_count(&lock) >= 3 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(Arc::strong_count(&lock) >= 3, "the close waits for the tab");
    // The phone's live control access is turned off while the close waits.
    allowed.store(false, Ordering::SeqCst);
    drop(busy);
    let err = closing.await.unwrap().unwrap_err();
    assert_eq!(err.code, "not_allowed");
    assert!(port.closes().is_empty(), "nothing reached the browser");
    assert!(port.open.lock().unwrap().contains_key("tab-1"));
}

#[tokio::test]
async fn a_release_queued_while_the_close_holds_the_tab_goes_out_before_the_close() {
    let port = ClosingPort::new(&["tab-1"]);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-1");
    let conn = hub.alloc_control_conn_id();
    hub.take_control(
        conn,
        Arc::new(AtomicBool::new(true)),
        &tid,
        Some("tab-1"),
        None,
    )
    .await
    .expect("take");
    // The viewer unsubscribes exactly after the close's first drain, inside its locked section (its
    // second lookup): the lease goes and its release is queued behind the close's tab lock.
    let weak = Arc::downgrade(&hub);
    port.lookups.store(0, Ordering::SeqCst);
    *port.on_lookup.lock().unwrap() = Some((
        2,
        Box::new(move || {
            if let Some(hub) = weak.upgrade() {
                hub.release_thread_for_connection(conn, &ThreadId::new("t-1"), Some("tab-1"));
            }
        }),
    ));
    let closed = close(&hub, "tab-1", false).await.expect("close");
    assert_eq!(closed, LiveTabClose::Closed);
    assert_eq!(port.ops(), ["take", "release", "close"]);
}

#[tokio::test]
async fn access_that_ends_while_the_browser_has_not_answered_drops_the_close() {
    let port = ClosingPort::new(&["tab-1"]);
    port.hold_close.store(true, Ordering::SeqCst);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let allowed = Arc::new(AtomicBool::new(true));
    let (closing_hub, flag) = (hub.clone(), allowed.clone());
    let closing = tokio::spawn(async move {
        let still_allowed = move || flag.load(Ordering::SeqCst);
        closing_hub
            .close_tab_as(LiveCloseTabRequest {
                thread_id: &ThreadId::new("t-1"),
                tab_id: "tab-1",
                remote: true,
                still_allowed: &still_allowed,
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), port.close_started.notified())
        .await
        .expect("the close reaches the browser");
    allowed.store(false, Ordering::SeqCst);
    let err = tokio::time::timeout(Duration::from_secs(10), closing)
        .await
        .expect("the close stops once access ends")
        .unwrap()
        .unwrap_err();
    assert_eq!(err.code, "not_allowed");
    assert!(
        port.close_dropped.load(Ordering::SeqCst),
        "the waiting close was dropped"
    );
    assert!(
        port.open.lock().unwrap().contains_key("tab-1"),
        "the tab stays open"
    );
}
