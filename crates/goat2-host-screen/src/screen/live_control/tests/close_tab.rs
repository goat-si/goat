//! A person closes a browser tab from a live view (`live_view_close_tab`, close.rs).

use super::*;
use goat2_contracts::subscribe::HostFrame;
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
}

/// What a test runs at one lookup of a tab.
type LookupHook = Box<dyn FnOnce() + Send>;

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
        })
    }
    fn closes(&self) -> Vec<ScreenTabRef> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter_map(|r| match r {
                ScreenTabRequest::Close { tab_ref, .. } => Some(tab_ref.clone()),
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
        diagnostic: None,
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
            ScreenTabRequest::Close { tab_ref, .. } => {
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

fn allowed() -> Arc<dyn Fn() -> bool + Send + Sync> {
    Arc::new(|| true)
}

async fn close(
    hub: &Arc<BrowserLiveFramesHub>,
    tab_id: &str,
    remote: bool,
) -> Result<LiveTabClose, LiveViewControlError> {
    hub.close_tab_as(LiveCloseTabRequest {
        thread_id: &ThreadId::new("t-1"),
        tab_id,
        remote,
        still_allowed: allowed(),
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
        closing_hub
            .close_tab_as(LiveCloseTabRequest {
                thread_id: &ThreadId::new("t-1"),
                tab_id: "tab-1",
                remote: true,
                still_allowed: Arc::new(move || flag.load(Ordering::SeqCst)),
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

/// A desktop attached to a real [crate::screen::relay::TabRelay] whose socket writer has not reached
/// the Close yet: each Close frame and its write gate wait here for the test.
struct HeldDesktop {
    relay: Arc<crate::screen::relay::TabRelay>,
    seq: u64,
    queued: Arc<Mutex<Vec<(HostFrame, crate::screen::relay::WriteGate)>>>,
    arrived: Arc<tokio::sync::Notify>,
}

fn held_desktop() -> (HeldDesktop, Arc<BrowserLiveFramesHub>) {
    use goat2_contracts::screen_relay::{
        ScreenRelayEpoch, ScreenRelayThreadKey, ScreenTabController, ScreenTabEventKind,
    };
    let relay = Arc::new(crate::screen::relay::TabRelay::with_credential(
        crate::screen::relay::new_credential(),
    ));
    relay.set_environment("env".into());
    let queued: Arc<Mutex<Vec<(HostFrame, crate::screen::relay::WriteGate)>>> = Arc::default();
    let arrived = Arc::new(tokio::sync::Notify::new());
    let (q, a) = (queued.clone(), arrived.clone());
    let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
        if matches!(
            &frame,
            HostFrame::ScreenTabRequest {
                request: ScreenTabRequest::Close { .. },
                ..
            }
        ) {
            q.lock().unwrap().push((frame, gate));
            a.notify_one();
        }
        true
    });
    let seq = relay.attach(
        ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
        sink,
    );
    assert!(relay.event_with_controller(
        seq,
        &ScreenRelayThreadKey::new("env:t-1").unwrap(),
        &tab("tab-1", 1),
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Agent),
    ));
    let port = Arc::new(crate::screen::headless_browser::FallbackTabPort::new(
        relay.clone(),
        None,
    ));
    let hub = BrowserLiveFramesHub::from_tabs(port);
    (
        HeldDesktop {
            relay,
            seq,
            queued,
            arrived,
        },
        hub,
    )
}

fn spawn_close(
    hub: &Arc<BrowserLiveFramesHub>,
    allowed: &Arc<AtomicBool>,
) -> tokio::task::JoinHandle<Result<LiveTabClose, LiveViewControlError>> {
    let (hub, flag) = (hub.clone(), allowed.clone());
    tokio::spawn(async move {
        hub.close_tab_as(LiveCloseTabRequest {
            thread_id: &ThreadId::new("t-1"),
            tab_id: "tab-1",
            remote: true,
            still_allowed: Arc::new(move || flag.load(Ordering::SeqCst)),
        })
        .await
    })
}

#[tokio::test]
async fn a_close_whose_grant_ends_while_queued_is_never_written_to_the_desktop() {
    let (desktop, hub) = held_desktop();
    let allowed = Arc::new(AtomicBool::new(true));
    let closing = spawn_close(&hub, &allowed);
    tokio::time::timeout(Duration::from_secs(10), desktop.arrived.notified())
        .await
        .expect("the Close reaches the desktop's queue");
    // The grant ends, and the desktop's writer reaches the Close right away.
    allowed.store(false, Ordering::SeqCst);
    let (mut frame, gate) = desktop.queued.lock().unwrap().pop().unwrap();
    assert!(
        gate.admit(&mut frame).is_none(),
        "the relay never lets it out"
    );
    let err = tokio::time::timeout(Duration::from_secs(10), closing)
        .await
        .expect("the close ends")
        .unwrap()
        .unwrap_err();
    assert_eq!(err.code, "not_allowed");
    let (live, _) = desktop.relay.watch_owners(&ThreadId::new("t-1"));
    assert_eq!(live.len(), 1, "the tab stays open");
}

#[tokio::test]
async fn a_close_the_desktop_admitted_finishes_even_if_the_grant_ends() {
    use goat2_contracts::screen_relay::{ScreenRelayThreadKey, ScreenTabEventKind, ScreenTabReset};
    let (desktop, hub) = held_desktop();
    let allowed = Arc::new(AtomicBool::new(true));
    let closing = spawn_close(&hub, &allowed);
    tokio::time::timeout(Duration::from_secs(10), desktop.arrived.notified())
        .await
        .expect("the Close reaches the desktop's queue");
    let (mut frame, gate) = desktop.queued.lock().unwrap().pop().unwrap();
    assert!(gate.admit(&mut frame).is_some(), "written while allowed");
    // The grant ends after the write: the desktop's close is not cut off, and the hub waits for it.
    allowed.store(false, Ordering::SeqCst);
    let HostFrame::ScreenTabRequest { id, request, .. } = frame else {
        unreachable!()
    };
    let ScreenTabRequest::Close { tab_ref, .. } = request else {
        unreachable!()
    };
    assert!(desktop.relay.event_with_controller(
        desktop.seq,
        &ScreenRelayThreadKey::new("env:t-1").unwrap(),
        &tab_ref,
        &ScreenTabEventKind::State,
        Some(&ScreenTabReset::Closed),
        None,
    ));
    desktop.relay.reply(
        desktop.seq,
        &id,
        ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(json!({})),
            receipt: None,
            truncated: false,
        },
    );
    let closed = tokio::time::timeout(Duration::from_secs(10), closing)
        .await
        .expect("the close ends")
        .unwrap()
        .expect("an admitted close reports its result");
    assert_eq!(closed, LiveTabClose::Closed);
}

/// A policy source the test turns restrictive (agent browser access off) at will.
struct SwitchedPolicy(Arc<AtomicBool>);

impl crate::screen::browser_policy::BrowserPolicySource for SwitchedPolicy {
    fn browser_policy(&self) -> crate::screen::browser_policy::BrowserPolicy {
        crate::screen::browser_policy::BrowserPolicy {
            agent_access: !self.0.load(Ordering::SeqCst),
            skill_disabled: false,
            blocked_hosts: Vec::new(),
            capture_redaction: Default::default(),
        }
    }
}

#[tokio::test]
async fn the_hosts_own_policy_closes_are_never_held_to_a_viewers_grant() {
    use goat2_contracts::screen_relay::{
        ScreenRelayEpoch, ScreenRelayThreadKey, ScreenTabController, ScreenTabEventKind,
        ScreenTabReset,
    };
    // An older desktop (it cannot enforce blocked hosts) showing agent tabs of two threads.
    let relay = Arc::new(crate::screen::relay::TabRelay::with_credential(
        crate::screen::relay::new_credential(),
    ));
    relay.set_environment("env".into());
    let queued: Arc<Mutex<Vec<(HostFrame, crate::screen::relay::WriteGate)>>> = Arc::default();
    let arrived = Arc::new(tokio::sync::Notify::new());
    let (q, a) = (queued.clone(), arrived.clone());
    let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
        if matches!(
            &frame,
            HostFrame::ScreenTabRequest {
                request: ScreenTabRequest::Close { .. },
                ..
            }
        ) {
            q.lock().unwrap().push((frame, gate));
            a.notify_one();
        }
        true
    });
    let seq = relay.attach_with_caps(
        ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
        sink,
        false,
        false,
    );
    let tab_b = ScreenTabRef {
        thread_id: ThreadId::new("env:t-2"),
        tab_id: ScreenRelayTabId::new("tab-b").unwrap(),
        generation: 1,
    };
    for (key, tab_ref) in [("env:t-1", tab("tab-1", 1)), ("env:t-2", tab_b.clone())] {
        assert!(relay.event_with_controller(
            seq,
            &ScreenRelayThreadKey::new(key).unwrap(),
            &tab_ref,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Agent),
        ));
    }
    let port = Arc::new(crate::screen::headless_browser::FallbackTabPort::new(
        relay.clone(),
        None,
    ));
    let deny = Arc::new(AtomicBool::new(false));
    let (_settings, settings_rx) =
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    port.set_browser_policy(Arc::new(SwitchedPolicy(deny.clone())), settings_rx);
    // The settings watcher applies the permissive policy and waits.
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    let hub = BrowserLiveFramesHub::from_tabs(port);
    // Agent browser access is turned off; a viewer's close of tab-1 is the first send to see it.
    deny.store(true, Ordering::SeqCst);
    let allowed = Arc::new(AtomicBool::new(true));
    let closing = spawn_close(&hub, &allowed);
    let mut admitted = Vec::new();
    for _ in 0..2 {
        loop {
            if let Some(held) = queued.lock().unwrap().pop() {
                let (mut frame, gate) = held;
                // The viewer lost its grant while the host's own teardown waits at the writer.
                allowed.store(false, Ordering::SeqCst);
                assert!(
                    gate.admit(&mut frame).is_some(),
                    "the host's policy close is written"
                );
                let HostFrame::ScreenTabRequest {
                    id,
                    thread_key,
                    request: ScreenTabRequest::Close { tab_ref, .. },
                    ..
                } = frame
                else {
                    unreachable!()
                };
                assert!(relay.event_with_controller(
                    seq,
                    &thread_key,
                    &tab_ref,
                    &ScreenTabEventKind::State,
                    Some(&ScreenTabReset::Closed),
                    None,
                ));
                relay.reply(
                    seq,
                    &id,
                    ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({})),
                        receipt: None,
                        truncated: false,
                    },
                );
                admitted.push(tab_ref.tab_id.as_str().to_owned());
                break;
            }
            tokio::time::timeout(Duration::from_secs(10), arrived.notified())
                .await
                .expect("the policy teardown reaches the desktop");
        }
    }
    admitted.sort();
    assert_eq!(
        admitted,
        ["tab-1", "tab-b"],
        "both agent tabs closed by the host"
    );
    // The viewer's own close finds its tab already gone: nothing of the viewer's was written.
    let closed = tokio::time::timeout(Duration::from_secs(10), closing)
        .await
        .expect("the close ends")
        .unwrap()
        .expect("the tab is gone");
    assert_eq!(closed, LiveTabClose::AlreadyGone);
    assert!(
        queued.lock().unwrap().is_empty(),
        "no further close was queued"
    );
}

/// A desktop that answers every Close `tab_closed`, with one tab the host still lists.
fn desktop_without_the_tab() -> (
    Arc<crate::screen::relay::TabRelay>,
    Arc<BrowserLiveFramesHub>,
) {
    use goat2_contracts::screen_relay::{
        ScreenRelayThreadKey, ScreenTabController, ScreenTabEventKind,
    };
    let relay = Arc::new(crate::screen::relay::TabRelay::with_credential(
        crate::screen::relay::new_credential(),
    ));
    relay.set_environment("env".into());
    let desktop = crate::screen::relay::fake::FakeDesktop::attach(&relay, |_| {
        Some(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::TabClosed,
            receipt: None,
            diagnostic: None,
        })
    });
    assert!(relay.event_with_controller(
        desktop.seq,
        &ScreenRelayThreadKey::new("env:t-1").unwrap(),
        &tab("tab-1", 1),
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Agent),
    ));
    let port = Arc::new(crate::screen::headless_browser::FallbackTabPort::new(
        relay.clone(),
        None,
    ));
    (relay, BrowserLiveFramesHub::from_tabs(port))
}

#[tokio::test]
async fn closing_a_tab_already_gone_tells_every_client() {
    let (relay, hub) = desktop_without_the_tab();
    let thread = ThreadId::new("t-1");
    let (_, mut changes) = relay.watch_owners(&thread);
    let allowed = Arc::new(AtomicBool::new(true));
    // The second close is another client's: it still shows the tab because it missed the first closed record.
    for round in 0..2 {
        let closed = spawn_close(&hub, &allowed).await.unwrap().unwrap();
        assert_eq!(closed, LiveTabClose::AlreadyGone);
        let record = changes
            .try_recv()
            .unwrap_or_else(|err| panic!("round {round}: no closed record ({err})"));
        assert!(record.closed);
        assert_eq!(record.tab_ref.tab_id.as_str(), "tab-1");
        assert!(changes.try_recv().is_err(), "told once per close");
        assert!(relay.watch_owners(&thread).0.is_empty());
    }
}
