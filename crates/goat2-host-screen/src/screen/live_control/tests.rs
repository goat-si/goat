use super::*;
use crate::screen::live_frames::BrowserLiveFramePort;
use crate::screen::relay::TabOwner;
use async_trait::async_trait;
use goat2_contracts::screen_relay::{ScreenRelayUrl, ScreenRelayValue};
use goat2_contracts::subscribe::BrowserTabOwner;
use goat2_contracts::{LiveViewInputText, LiveViewKeyAction};
use serde_json::json;
use tokio::sync::Notify;

struct ControlFakePort {
    sent_ops: Mutex<Vec<String>>,
    owners_tx: tokio::sync::broadcast::Sender<TabOwner>,
    block_take: Option<(Arc<Notify>, Arc<Notify>)>,
}

impl ControlFakePort {
    fn new(block_take: Option<(Arc<Notify>, Arc<Notify>)>) -> Arc<Self> {
        let (owners_tx, _) = tokio::sync::broadcast::channel(16);
        Arc::new(Self {
            sent_ops: Mutex::new(Vec::new()),
            owners_tx,
            block_take,
        })
    }
}

#[async_trait]
impl BrowserLiveFramePort for ControlFakePort {
    fn enabled(&self) -> bool {
        true
    }

    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("env:{}", thread_id.as_str()))
    }

    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef> {
        Some(ScreenTabRef {
            thread_id: ThreadId::new(format!("env:{}", thread_id.as_str())),
            tab_id: ScreenRelayTabId::new(tab_id.unwrap_or("tab-1"))?,
            generation: 1,
        })
    }

    fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}

    async fn send_live_frame(
        &self,
        _thread_id: &ThreadId,
        request: ScreenTabRequest,
        _deadline: Instant,
    ) -> TabSend {
        match request {
            ScreenTabRequest::HumanTakeControl { .. } => {
                self.sent_ops.lock().unwrap().push("take".into());
                if let Some((started, release)) = &self.block_take {
                    started.notify_waiters();
                    release.notified().await;
                }
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: ScreenRelayValue::new(json!({
                        "viewportWidth": 1280,
                        "viewportHeight": 800
                    })),
                    receipt: None,
                    truncated: false,
                })
            }
            ScreenTabRequest::HumanReleaseControl { .. } => {
                self.sent_ops.lock().unwrap().push("release".into());
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: ScreenRelayValue::new(json!({})),
                    receipt: None,
                    truncated: false,
                })
            }
            ScreenTabRequest::HumanInput { event, .. } => {
                self.sent_ops
                    .lock()
                    .unwrap()
                    .push(format!("input:{event:?}"));
                let val = match event {
                    LiveViewInputEvent::Probe { .. } => json!({ "editable": true }),
                    _ => json!({}),
                };
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: ScreenRelayValue::new(val),
                    receipt: None,
                    truncated: false,
                })
            }
            _ => TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::CaptureTimeout,
                receipt: None,
                diagnostic: None,
            }),
        }
    }

    fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
        Some(self.owners_tx.subscribe())
    }
}

#[tokio::test]
async fn exclusive_lease_blocks_other_viewers_and_enforces_shortcuts_and_disconnect_cleanup() {
    let port = ControlFakePort::new(None);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-1");
    let c1 = hub.alloc_control_conn_id();
    let c2 = hub.alloc_control_conn_id();

    // Input before take_control fails closed with not_in_control.
    let err = hub
        .send_input(
            c1,
            &tid,
            Some("tab-1"),
            LiveViewInputEvent::Text {
                text: LiveViewInputText::new("hi").unwrap(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_in_control");

    // Conn 1 takes control -> controller=You + viewport dims + is_human_takeover=true.
    let alive1 = Arc::new(AtomicBool::new(true));
    let alive2 = Arc::new(AtomicBool::new(true));
    let state1 = hub
        .take_control(c1, Arc::clone(&alive1), &tid, Some("tab-1"), None)
        .await
        .expect("take c1");
    assert_eq!(state1.controller, LiveViewController::You);
    assert_eq!(state1.viewport_width, Some(1280));
    assert_eq!(state1.viewport_height, Some(800));
    assert!(hub.is_human_takeover(&tid, "tab-1"));

    // Idempotent re-take by same connection preserves cached viewport dimensions (P2-3).
    let state1_again = hub
        .take_control(c1, Arc::clone(&alive1), &tid, Some("tab-1"), None)
        .await
        .expect("re-take c1");
    assert_eq!(state1_again.controller, LiveViewController::You);
    assert_eq!(state1_again.viewport_width, Some(1280));
    assert_eq!(state1_again.viewport_height, Some(800));

    // Conn 2 attempting take_control sees AnotherViewer and cannot inject input.
    let state2 = hub
        .take_control(c2, Arc::clone(&alive2), &tid, Some("tab-1"), None)
        .await
        .expect("take c2");
    assert_eq!(state2.controller, LiveViewController::AnotherViewer);
    // Non-owner release reports AnotherViewer (P3-2) and does not release conn 1.
    let non_owner_rel = hub
        .release_control(c2, &tid, Some("tab-1"))
        .await
        .expect("release c2");
    assert_eq!(non_owner_rel.controller, LiveViewController::AnotherViewer);
    assert!(hub.is_human_takeover(&tid, "tab-1"));

    let err2 = hub
        .send_input(
            c2,
            &tid,
            Some("tab-1"),
            LiveViewInputEvent::Probe { x: 1, y: 2 },
        )
        .await
        .unwrap_err();
    assert_eq!(err2.code, "not_in_control");

    // Dangerous shortcuts blocked at host across key, code, and keyCode (P1-3).
    let before_ops = port.sent_ops.lock().unwrap().len();
    for (key, code, key_code, modifiers) in [
        ("q", "KeyQ", Some(81), 4),
        ("ˆ", "KeyI", Some(73), 5),
        ("∆", "KeyJ", Some(74), 5),
        ("Unidentified", "F12", Some(123), 0),
        ("Unidentified", "", Some(115), 1),
    ] {
        let bad_key = hub
            .send_input(
                c1,
                &tid,
                Some("tab-1"),
                LiveViewInputEvent::Key {
                    action: LiveViewKeyAction::Down,
                    key: key.into(),
                    code: code.into(),
                    key_code,
                    text: None,
                    modifiers,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(bad_key.code, "invalid_request");
    }
    assert_eq!(port.sent_ops.lock().unwrap().len(), before_ops);

    // Probe succeeds for owning conn 1 and returns editable=true.
    let ack = hub
        .send_input(
            c1,
            &tid,
            Some("tab-1"),
            LiveViewInputEvent::Probe { x: 50, y: 60 },
        )
        .await
        .expect("probe");
    assert_eq!(ack.editable, Some(true));

    // Disconnect cleanup clears human_takeover synchronously; immediate Viewer 2 takeover
    // runs Viewer 1's HumanReleaseControl strictly BEFORE Viewer 2's HumanTakeControl (P1-1).
    port.sent_ops.lock().unwrap().clear();
    hub.release_all_for_connection(c1);
    assert!(!hub.is_human_takeover(&tid, "tab-1"));
    let state2_take = hub
        .take_control(c2, Arc::clone(&alive2), &tid, Some("tab-1"), None)
        .await
        .expect("take c2 after c1 disconnect");
    assert_eq!(state2_take.controller, LiveViewController::You);
    assert!(hub.is_human_takeover(&tid, "tab-1"));
    let ops = port.sent_ops.lock().unwrap().clone();
    assert_eq!(
        ops,
        vec!["release".to_owned(), "take".to_owned()],
        "Viewer 1 release must execute strictly before Viewer 2 take (no inversion)"
    );

    // P0-4: Dead connection `alive=false` before reservation fails closed with zero browser calls.
    let c3 = hub.alloc_control_conn_id();
    let dead_alive = Arc::new(AtomicBool::new(false));
    let before_dead = port.sent_ops.lock().unwrap().len();
    let dead_err = hub
        .take_control(
            c3,
            dead_alive,
            &ThreadId::new("t-dead"),
            Some("tab-1"),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(dead_err.code, "not_in_control");
    assert!(!hub.is_human_takeover(&ThreadId::new("t-dead"), "tab-1"));
    assert_eq!(port.sent_ops.lock().unwrap().len(), before_dead);
}

#[tokio::test]
async fn disconnect_mid_takeover_fails_closed_and_releases_tab() {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let port = ControlFakePort::new(Some((started.clone(), release.clone())));
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-race");
    let c1 = hub.alloc_control_conn_id();
    let alive1 = Arc::new(AtomicBool::new(true));

    let started_wait = started.notified();
    tokio::pin!(started_wait);
    let hub_clone = Arc::clone(&hub);
    let tid_clone = tid.clone();
    let alive_clone = Arc::clone(&alive1);
    let take_task = tokio::spawn(async move {
        hub_clone
            .take_control(c1, alive_clone, &tid_clone, Some("tab-1"), None)
            .await
    });

    tokio::time::timeout(Duration::from_secs(2), started_wait)
        .await
        .expect("take did not enter flight");
    // Viewer disconnects WHILE HumanTakeControl is still in flight.
    alive1.store(false, Ordering::SeqCst);
    hub.release_all_for_connection(c1);
    release.notify_waiters();

    let outcome = take_task.await.expect("join");
    assert_eq!(outcome.unwrap_err().code, "not_in_control");
    assert!(!hub.is_human_takeover(&tid, "tab-1"));
    assert!(
        port.sent_ops
            .lock()
            .unwrap()
            .iter()
            .any(|op| op == "release")
    );
}

#[tokio::test]
async fn desktop_tab_close_and_lag_revoke_active_leases_and_release_browser() {
    let port = ControlFakePort::new(None);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-close");
    let c1 = hub.alloc_control_conn_id();
    let alive1 = Arc::new(AtomicBool::new(true));

    let notified = Arc::new(Mutex::new(Vec::new()));
    let revoked_signal = Arc::new(Notify::new());
    let notified_cb = Arc::clone(&notified);
    let revoked_cb = Arc::clone(&revoked_signal);
    // Even WITHOUT an open preview subscription, take_control starts the owner watcher
    // synchronously so immediate tab close/guest-replace/lag events revoke the lease.
    let _ = hub
        .take_control(
            c1,
            Arc::clone(&alive1),
            &tid,
            Some("tab-1"),
            Some(Arc::new(move |state| {
                notified_cb.lock().unwrap().push(state);
                revoked_cb.notify_waiters();
            })),
        )
        .await
        .expect("take");
    assert!(hub.is_human_takeover(&tid, "tab-1"));

    let tab_ref = ScreenTabRef {
        thread_id: ThreadId::new("env:t-close"),
        tab_id: ScreenRelayTabId::new("tab-1").unwrap(),
        generation: 1,
    };
    let wait_revoked = revoked_signal.notified();
    tokio::pin!(wait_revoked);
    assert!(
        port.owners_tx
            .send(TabOwner::for_test(
                tab_ref,
                BrowserTabOwner::Indeterminate,
                1,
                true,
            ))
            .is_ok(),
        "owner watcher must be subscribed synchronously before take_control returns"
    );
    tokio::time::timeout(Duration::from_secs(2), wait_revoked)
        .await
        .expect("expected synchronous revocation callback on tab close");
    assert!(!hub.is_human_takeover(&tid, "tab-1"));
    {
        let events = notified.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].controller, LiveViewController::None);
        assert!(!events[0].can_operate);
    }

    // Also prove guest_replaced (generation bump while tab stays open) revokes the stale lease.
    let revoked_gen = Arc::new(Notify::new());
    let revoked_gen_cb = Arc::clone(&revoked_gen);
    let _ = hub
        .take_control(
            c1,
            Arc::clone(&alive1),
            &tid,
            Some("tab-1"),
            Some(Arc::new(move |_| {
                revoked_gen_cb.notify_waiters();
            })),
        )
        .await
        .expect("re-take");
    assert!(hub.is_human_takeover(&tid, "tab-1"));
    let wait_gen = revoked_gen.notified();
    tokio::pin!(wait_gen);
    let _ = port.owners_tx.send(TabOwner::for_test(
        ScreenTabRef {
            thread_id: ThreadId::new("env:t-close"),
            tab_id: ScreenRelayTabId::new("tab-1").unwrap(),
            generation: 2,
        },
        BrowserTabOwner::Agent,
        2,
        false,
    ));
    tokio::time::timeout(Duration::from_secs(2), wait_gen)
        .await
        .expect("expected revocation on generation bump");
    assert!(!hub.is_human_takeover(&tid, "tab-1"));

    // P1-2: Broadcast lag revokes active leases AND dispatches HumanReleaseControl to browser.
    let revoked_lag = Arc::new(Notify::new());
    let revoked_lag_cb = Arc::clone(&revoked_lag);
    let _ = hub
        .take_control(
            c1,
            Arc::clone(&alive1),
            &tid,
            Some("tab-1"),
            Some(Arc::new(move |_| {
                revoked_lag_cb.notify_waiters();
            })),
        )
        .await
        .expect("re-take for lag");
    port.sent_ops.lock().unwrap().clear();
    let wait_lag = revoked_lag.notified();
    tokio::pin!(wait_lag);
    // Overflow the 16-slot broadcast channel to trigger RecvError::Lagged.
    for seq in 10..40 {
        let _ = port.owners_tx.send(TabOwner::for_test(
            ScreenTabRef {
                thread_id: ThreadId::new("env:other-thread"),
                tab_id: ScreenRelayTabId::new("tab-other").unwrap(),
                generation: 1,
            },
            BrowserTabOwner::Agent,
            seq,
            false,
        ));
    }
    tokio::time::timeout(Duration::from_secs(2), wait_lag)
        .await
        .expect("expected revocation on broadcast lag");
    assert!(!hub.is_human_takeover(&tid, "tab-1"));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if port
                .sent_ops
                .lock()
                .unwrap()
                .iter()
                .any(|op| op == "release")
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect(
        "broadcast lag revoke_all must dispatch HumanReleaseControl to release held browser input",
    );
}

#[tokio::test]
async fn synchronous_thread_release_scopes_to_thread_blocks_inputs_and_serializes_next_takeover() {
    let port = ControlFakePort::new(None);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let t1 = ThreadId::new("t-rel-1");
    let t2 = ThreadId::new("t-rel-2");
    let c1 = hub.alloc_control_conn_id();
    let c2 = hub.alloc_control_conn_id();
    let conn_alive1 = Arc::new(AtomicBool::new(true));
    let conn_alive2 = Arc::new(AtomicBool::new(true));

    hub.take_control(c1, Arc::clone(&conn_alive1), &t1, Some("tab-1"), None)
        .await
        .expect("take t1");
    hub.take_control(c1, Arc::clone(&conn_alive1), &t2, Some("tab-1"), None)
        .await
        .expect("take t2");
    assert!(hub.is_human_takeover(&t1, "tab-1"));
    assert!(hub.is_human_takeover(&t2, "tab-1"));

    port.sent_ops.lock().unwrap().clear();
    let released = hub.release_thread_for_connection(c1, &t1, None);
    assert_eq!(released.controller, LiveViewController::Agent);
    assert!(!hub.is_human_takeover(&t1, "tab-1"));
    assert!(
        hub.is_human_takeover(&t2, "tab-1"),
        "other thread lease must remain intact"
    );

    // Any queued input for t1 immediately fails not_in_control with zero browser dispatch.
    let err = hub
        .send_input(
            c1,
            &t1,
            Some("tab-1"),
            LiveViewInputEvent::Probe { x: 10, y: 20 },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_in_control");

    // Viewer 2 taking t1 runs Viewer 1's pending HumanReleaseControl strictly BEFORE Viewer 2's take.
    let state2 = hub
        .take_control(c2, Arc::clone(&conn_alive2), &t1, Some("tab-1"), None)
        .await
        .expect("take c2 after sync thread release");
    assert_eq!(state2.controller, LiveViewController::You);
    assert_eq!(
        *port.sent_ops.lock().unwrap(),
        vec!["release".to_owned(), "take".to_owned()]
    );

    // Per-thread ControlAlive=false cancels takeover fail-closed even while conn_alive is true.
    let t_alive = Arc::new(AtomicBool::new(false));
    let before = port.sent_ops.lock().unwrap().len();
    let cancelled = hub
        .take_control(
            c1,
            ControlAlive::with_thread(Arc::clone(&conn_alive1), t_alive),
            &ThreadId::new("t-cancelled"),
            Some("tab-1"),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(cancelled.code, "not_in_control");
    assert_eq!(port.sent_ops.lock().unwrap().len(), before);
}

#[tokio::test]
async fn tab_op_locks_prunes_closed_and_released_tabs_without_breaking_serialization() {
    let port = ControlFakePort::new(None);
    let hub = BrowserLiveFramesHub::new(port);
    let table = LiveControlTable::default();
    let conn = table.alloc_conn_id();
    let alive = ControlAlive::from(Arc::new(AtomicBool::new(true)));

    // While a tab lock is actively held, concurrent callers for the same tab get the same Arc.
    let key_active = ("t-active".to_owned(), "tab-active".to_owned());
    let l1 = table.tab_op_lock(&key_active);
    let l2 = table.tab_op_lock(&key_active);
    assert!(
        Arc::ptr_eq(&l1, &l2),
        "concurrent callers on same tab must share the exact same serialization mutex"
    );
    drop(l1);
    drop(l2);

    // Create and close/release 20 distinct tabs across threads.
    for i in 0..20 {
        let tid = ThreadId::new(format!("t-prune-{i}"));
        let tab = format!("tab-{i}");
        table
            .take_control(&hub, conn, alive.clone(), &tid, Some(&tab), None)
            .await
            .expect("take_control");
        if i % 2 == 0 {
            table.release_thread_for_connection(hub.clone(), conn, &tid, Some(&tab), false);
        } else {
            let tab_ref = ScreenTabRef {
                thread_id: ThreadId::new(format!("env:t-prune-{i}")),
                tab_id: ScreenRelayTabId::new(&tab).unwrap(),
                generation: 1,
            };
            table.revoke_by_tab_ref(hub.clone(), &tab_ref, false);
        }
    }

    let remaining = table.tab_op_locks.lock().unwrap().len();
    assert_eq!(
        remaining, 0,
        "closed/released tabs must be pruned from tab_op_locks instead of leaking ({remaining} entries left)"
    );
}

struct NavFakePort {
    has_tab: Mutex<bool>,
    human_navigate_supported: AtomicBool,
    navigate_refusal: Mutex<Option<ScreenTabRefusalReason>>,
    open_fails: AtomicBool,
    sent_ops: Mutex<Vec<String>>,
    owners_tx: tokio::sync::broadcast::Sender<TabOwner>,
    block_navigate: Mutex<Option<(Arc<Notify>, Arc<Notify>)>>,
}

impl NavFakePort {
    fn new(has_tab: bool, human_navigate_supported: bool) -> Arc<Self> {
        let (owners_tx, _) = tokio::sync::broadcast::channel(16);
        Arc::new(Self {
            has_tab: Mutex::new(has_tab),
            human_navigate_supported: AtomicBool::new(human_navigate_supported),
            navigate_refusal: Mutex::new(None),
            open_fails: AtomicBool::new(false),
            sent_ops: Mutex::new(Vec::new()),
            owners_tx,
            block_navigate: Mutex::new(None),
        })
    }
}

#[async_trait]
impl BrowserLiveFramePort for NavFakePort {
    fn enabled(&self) -> bool {
        true
    }

    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("env:{}", thread_id.as_str()))
    }

    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef> {
        if !*self.has_tab.lock().unwrap() {
            return None;
        }
        Some(ScreenTabRef {
            thread_id: ThreadId::new(format!("env:{}", thread_id.as_str())),
            tab_id: ScreenRelayTabId::new(tab_id.unwrap_or("tab-1"))?,
            generation: 1,
        })
    }

    fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {
        *self.has_tab.lock().unwrap() = false;
    }

    async fn send_live_frame(
        &self,
        thread_id: &ThreadId,
        request: ScreenTabRequest,
        _deadline: Instant,
    ) -> TabSend {
        match request {
            ScreenTabRequest::Open { url } => {
                self.sent_ops
                    .lock()
                    .unwrap()
                    .push(format!("open:{}", url.as_str()));
                if self.open_fails.load(Ordering::SeqCst) {
                    return TabSend::Answered(ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::TabLimit,
                        receipt: None,
                        diagnostic: None,
                    });
                }
                *self.has_tab.lock().unwrap() = true;
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: Some(ScreenTabRef {
                        thread_id: ThreadId::new(format!("env:{}", thread_id.as_str())),
                        tab_id: ScreenRelayTabId::new("tab-opened").unwrap(),
                        generation: 1,
                    }),
                    value: ScreenRelayValue::new(json!({
                        "viewportWidth": 1280,
                        "viewportHeight": 800
                    })),
                    receipt: None,
                    truncated: false,
                })
            }
            ScreenTabRequest::HumanNavigate { url, .. } => {
                self.sent_ops
                    .lock()
                    .unwrap()
                    .push(format!("human_navigate:{}", url.as_str()));
                let block = self.block_navigate.lock().unwrap().clone();
                if let Some((started, finish)) = block {
                    started.notify_one();
                    finish.notified().await;
                }
                if !self.human_navigate_supported.load(Ordering::SeqCst) {
                    return TabSend::Answered(ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::UnsupportedOp,
                        receipt: None,
                        diagnostic: None,
                    });
                }
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: ScreenRelayValue::new(json!({
                        "viewportWidth": 1440,
                        "viewportHeight": 900
                    })),
                    receipt: None,
                    truncated: false,
                })
            }
            ScreenTabRequest::Navigate { url, .. } => {
                self.sent_ops
                    .lock()
                    .unwrap()
                    .push(format!("navigate:{}", url.as_str()));
                if let Some(reason) = self.navigate_refusal.lock().unwrap().clone() {
                    return TabSend::Answered(ScreenTabOutcome::Refused {
                        reason,
                        receipt: None,
                        diagnostic: None,
                    });
                }
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: ScreenRelayValue::new(json!({})),
                    receipt: None,
                    truncated: false,
                })
            }
            ScreenTabRequest::HumanTakeControl { .. } => {
                self.sent_ops.lock().unwrap().push("take".into());
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: ScreenRelayValue::new(json!({
                        "viewportWidth": 1280,
                        "viewportHeight": 800
                    })),
                    receipt: None,
                    truncated: false,
                })
            }
            ScreenTabRequest::HumanReleaseControl { .. } => {
                self.sent_ops.lock().unwrap().push("release".into());
                TabSend::Answered(ScreenTabOutcome::Ok {
                    tab_ref: None,
                    value: ScreenRelayValue::new(json!({})),
                    receipt: None,
                    truncated: false,
                })
            }
            _ => TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::CaptureTimeout,
                receipt: None,
                diagnostic: None,
            }),
        }
    }

    fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
        Some(self.owners_tx.subscribe())
    }
}

#[tokio::test]
async fn release_control_revokes_during_slow_navigation() {
    let port = NavFakePort::new(true, true);
    let started = Arc::new(Notify::new());
    let finish = Arc::new(Notify::new());
    *port.block_navigate.lock().unwrap() = Some((started.clone(), finish.clone()));
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-slow-nav");
    let conn = hub.alloc_control_conn_id();
    let alive = Arc::new(AtomicBool::new(true));
    hub.take_control(conn, alive.clone(), &tid, Some("tab-1"), None)
        .await
        .expect("take control");
    let nav_hub = hub.clone();
    let nav_tid = tid.clone();
    let navigation = tokio::spawn(async move {
        nav_hub
            .navigate_tab(
                conn,
                alive,
                &nav_tid,
                Some("tab-1"),
                ScreenRelayUrl::new("https://example.com").unwrap(),
                false,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), started.notified())
        .await
        .expect("navigation started");
    let released = tokio::time::timeout(
        Duration::from_millis(500),
        hub.release_control(conn, &tid, Some("tab-1")),
    )
    .await;
    if released.is_ok() {
        let err = hub
            .send_input(
                conn,
                &tid,
                Some("tab-1"),
                LiveViewInputEvent::Probe { x: 1, y: 2 },
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "not_in_control");
        assert!(!hub.is_human_takeover(&tid, "tab-1"));
    }
    finish.notify_one();
    navigation
        .await
        .expect("navigation task")
        .expect("navigation reply");
    assert!(
        released.is_ok(),
        "release waited for an in-flight navigation"
    );
    let next = hub.alloc_control_conn_id();
    hub.take_control(
        next,
        Arc::new(AtomicBool::new(true)),
        &tid,
        Some("tab-1"),
        None,
    )
    .await
    .expect("next viewer takes control");
    let ops = port.sent_ops.lock().unwrap();
    let release_pos = ops
        .iter()
        .position(|op| op == "release")
        .expect("queued cleanup");
    let next_take_pos = ops.iter().rposition(|op| op == "take").expect("next take");
    assert!(
        release_pos < next_take_pos,
        "old cleanup must precede the next takeover"
    );
}

#[test]
fn validate_live_navigation_url_allows_only_http_and_https_with_host() {
    assert!(validate_live_navigation_url("https://example.com/login").is_ok());
    assert!(validate_live_navigation_url("http://127.0.0.1:3000/app").is_ok());
    assert!(validate_live_navigation_url("http://[::1]:8080/").is_ok());
    for bad in [
        "",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "data:text/html,hi",
        "chrome://settings",
        "https://",
        "https:///path",
        "https://example.com/has space",
        "https://example.com/\nfoo",
    ] {
        assert_eq!(
            validate_live_navigation_url(bad).unwrap_err().code,
            "invalid_request",
            "expected {bad:?} to be refused"
        );
    }
}

#[tokio::test]
async fn navigate_existing_tab_requires_ready_lease() {
    let port = NavFakePort::new(true, true);
    let hub = BrowserLiveFramesHub::new(port.clone());
    let tid = ThreadId::new("t-nav-unleased");
    let result = hub
        .navigate_tab(
            hub.alloc_control_conn_id(),
            Arc::new(AtomicBool::new(true)),
            &tid,
            Some("tab-1"),
            ScreenRelayUrl::new("https://example.com").unwrap(),
            false,
        )
        .await;
    assert!(
        matches!(result, Err(ref err) if err.code == "not_in_control"),
        "existing tab must refuse navigation without a ready lease: {result:?}"
    );
    assert!(port.sent_ops.lock().unwrap().is_empty());
}

#[tokio::test]
async fn navigate_tab_opens_when_missing_keeps_lease_on_human_navigate_and_falls_back_cleanly() {
    let tid = ThreadId::new("t-nav");
    let alive = Arc::new(AtomicBool::new(true));

    // 1. No tab open (windowGone): opens a new tab and returns controller=None + new tab_id.
    let port_empty = NavFakePort::new(false, true);
    let hub_empty = BrowserLiveFramesHub::new(port_empty.clone());
    let c1 = hub_empty.alloc_control_conn_id();
    let opened = hub_empty
        .navigate_tab(
            c1,
            Arc::clone(&alive),
            &tid,
            None,
            ScreenRelayUrl::new("https://example.com").unwrap(),
            false,
        )
        .await
        .expect("open from empty");
    assert_eq!(
        opened.tab_id.as_ref().map(|t| t.as_str()),
        Some("tab-opened")
    );
    assert_eq!(opened.controller, LiveViewController::None);
    assert_eq!(
        *port_empty.sent_ops.lock().unwrap(),
        vec!["open:https://example.com".to_owned()]
    );

    // 2. Existing controlled tab on desktop (`HumanNavigate` supported): navigates in-place,
    //    NEVER releases takeover to agent, and blocks another viewer fail-closed.
    let port_desk = NavFakePort::new(true, true);
    let hub_desk = BrowserLiveFramesHub::new(port_desk.clone());
    let c_owner = hub_desk.alloc_control_conn_id();
    let c_other = hub_desk.alloc_control_conn_id();
    hub_desk
        .take_control(c_owner, Arc::clone(&alive), &tid, Some("tab-1"), None)
        .await
        .expect("take");
    let other_err = hub_desk
        .navigate_tab(
            c_other,
            Arc::clone(&alive),
            &tid,
            Some("tab-1"),
            ScreenRelayUrl::new("https://other.example").unwrap(),
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(other_err.code, "not_in_control");

    let nav_res = hub_desk
        .navigate_tab(
            c_owner,
            Arc::clone(&alive),
            &tid,
            Some("tab-1"),
            ScreenRelayUrl::new("https://docs.rs").unwrap(),
            false,
        )
        .await
        .expect("in-place human navigate");
    assert_eq!(nav_res.controller, LiveViewController::You);
    assert_eq!(nav_res.tab_id.as_ref().map(|t| t.as_str()), Some("tab-1"));
    assert_eq!(nav_res.viewport_width, Some(1440));
    assert!(hub_desk.is_human_takeover(&tid, "tab-1"));
    assert_eq!(
        *port_desk.sent_ops.lock().unwrap(),
        vec![
            "take".to_owned(),
            "human_navigate:https://docs.rs".to_owned()
        ]
    );

    // 3. Backend without `human_navigate` (e.g. the headless browser):
    //    - Unleased tab is refused without dispatch.
    //    - Controlled tab opens via `Open` first; if `Open` fails, old lease stays intact;
    //      if `Open` succeeds, old lease is released cleanly and new tab_id is returned.
    let port_helper = NavFakePort::new(true, false);
    let hub_helper = BrowserLiveFramesHub::new(port_helper.clone());
    let c_h = hub_helper.alloc_control_conn_id();
    let unleased_nav = hub_helper
        .navigate_tab(
            c_h,
            Arc::clone(&alive),
            &tid,
            Some("tab-1"),
            ScreenRelayUrl::new("https://example.org").unwrap(),
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(unleased_nav.code, "not_in_control");
    assert!(port_helper.sent_ops.lock().unwrap().is_empty());

    port_helper.sent_ops.lock().unwrap().clear();
    hub_helper
        .take_control(c_h, Arc::clone(&alive), &tid, Some("tab-1"), None)
        .await
        .expect("take helper");
    port_helper.open_fails.store(true, Ordering::SeqCst);
    let open_fail = hub_helper
        .navigate_tab(
            c_h,
            Arc::clone(&alive),
            &tid,
            Some("tab-1"),
            ScreenRelayUrl::new("https://fail.example").unwrap(),
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(open_fail.code, "not_available");
    assert!(
        hub_helper.is_human_takeover(&tid, "tab-1"),
        "failed Open fallback must keep existing takeover lease intact"
    );

    port_helper.open_fails.store(false, Ordering::SeqCst);
    port_helper.sent_ops.lock().unwrap().clear();
    let reopened = hub_helper
        .navigate_tab(
            c_h,
            Arc::clone(&alive),
            &tid,
            Some("tab-1"),
            ScreenRelayUrl::new("https://fresh.example").unwrap(),
            false,
        )
        .await
        .expect("controlled fallback open");
    assert_eq!(
        reopened.tab_id.as_ref().map(|t| t.as_str()),
        Some("tab-opened")
    );
    assert_eq!(reopened.controller, LiveViewController::None);
    assert!(!hub_helper.is_human_takeover(&tid, "tab-1"));
    assert_eq!(
        *port_helper.sent_ops.lock().unwrap(),
        vec![
            "human_navigate:https://fresh.example".to_owned(),
            "open:https://fresh.example".to_owned(),
            "release".to_owned(),
        ]
    );
}

mod close_tab;
mod remote_guard;
