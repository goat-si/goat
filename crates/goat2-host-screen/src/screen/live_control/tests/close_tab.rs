//! A person closes a browser tab from a live view (`live_view_close_tab`, close.rs).

use super::*;
use std::collections::HashMap as Map;

/// A browser holding open tabs of thread "t-1" (by id, with their generation).
struct ClosingPort {
    open: Mutex<Map<String, u64>>,
    /// Known tabs whose browser is unreachable now.
    unreachable: Mutex<Vec<String>>,
    /// Answer the next Close with StaleGeneration and give the tab a new generation.
    stale_once: AtomicBool,
    sent: Mutex<Vec<ScreenTabRequest>>,
}

impl ClosingPort {
    fn new(tabs: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            open: Mutex::new(tabs.iter().map(|t| ((*t).to_owned(), 1)).collect()),
            unreachable: Mutex::new(Vec::new()),
            stale_once: AtomicBool::new(false),
            sent: Mutex::new(Vec::new()),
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
}

fn tab(id: &str, generation: u64) -> ScreenTabRef {
    ScreenTabRef {
        thread_id: ThreadId::new("env:t-1"),
        tab_id: ScreenRelayTabId::new(id).unwrap(),
        generation,
    }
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
        if let ScreenTabRequest::Close { tab_ref } = &request {
            let mut open = self.open.lock().unwrap();
            let Some(generation) = open.get_mut(tab_ref.tab_id.as_str()) else {
                return TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::TabClosed,
                    receipt: None,
                });
            };
            if self.stale_once.swap(false, Ordering::SeqCst) || *generation != tab_ref.generation {
                *generation += 1;
                return TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::StaleGeneration,
                    receipt: None,
                });
            }
            open.remove(tab_ref.tab_id.as_str());
        }
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(json!({})),
            receipt: None,
            truncated: false,
        })
    }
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

    let closed = hub.close_tab_as(&tid, "tab-1", false).await.expect("close");
    assert_eq!(closed, LiveTabClose::Closed);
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
    let again = hub.close_tab_as(&tid, "tab-1", false).await.expect("again");
    assert_eq!(again, LiveTabClose::AlreadyGone);
    assert_eq!(port.closes().len(), 1);
}

#[tokio::test]
async fn a_tab_that_moved_on_while_closing_is_closed_at_its_new_generation() {
    let port = ClosingPort::new(&["tab-1"]);
    port.stale_once.store(true, Ordering::SeqCst);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let closed = hub
        .close_tab_as(&ThreadId::new("t-1"), "tab-1", false)
        .await
        .expect("close");
    assert_eq!(closed, LiveTabClose::Closed);
    assert_eq!(port.closes(), [tab("tab-1", 1), tab("tab-1", 2)]);
    assert!(port.open.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_tab_on_an_unreachable_browser_is_not_reported_closed() {
    let port = ClosingPort::new(&[]);
    port.unreachable.lock().unwrap().push("tab-1".into());
    let hub = BrowserLiveFramesHub::new(port.clone());
    let err = hub
        .close_tab_as(&ThreadId::new("t-1"), "tab-1", false)
        .await
        .unwrap_err();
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
    let err = hub.close_tab_as(&tid, "tab-1", true).await.unwrap_err();
    assert_eq!(err.code, "live_view_paused");
    assert!(port.closes().is_empty());
    let closed = hub
        .close_tab_as(&tid, "tab-1", false)
        .await
        .expect("local close");
    assert_eq!(closed, LiveTabClose::Closed);
}
