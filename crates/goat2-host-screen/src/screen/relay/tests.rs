use super::fake::{EPOCH, FakeDesktop, tab};
use super::*;
use goat2_contracts::screen_relay::{ScreenRelayUrl, ScreenTabUnknownReason};
use serde_json::json;
use std::time::Duration;

fn relay() -> Arc<TabRelay> {
    let relay = Arc::new(TabRelay::with_credential(new_credential()));
    relay.set_environment("env".into());
    relay
}

fn owner_for_test(relay: &TabRelay, thread: &ThreadId) -> Option<(String, u64)> {
    relay
        .watch_owners(thread)
        .0
        .first()
        .map(|entry| (entry.owner.as_str().to_owned(), entry.sequence))
}

fn report_owner_for_test(
    relay: &TabRelay,
    seq: u64,
    key: &ScreenRelayThreadKey,
    tab: &ScreenTabRef,
    owner: ScreenTabController,
) -> bool {
    relay.event_with_controller(
        seq,
        key,
        tab,
        &ScreenTabEventKind::State,
        None,
        Some(&owner),
    )
}

#[test]
fn ownership_changes_are_sequenced_and_detach_is_unknown() {
    let relay = relay();
    let (seq, _) = holding(&relay);
    let key = ScreenRelayThreadKey::new("env:t".to_owned()).unwrap();
    let tab_ref = tab("env:t", "tab", 1);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &tab_ref,
        ScreenTabController::Agent
    ));
    let first = owner_for_test(&relay, &ThreadId::new("t")).expect("tab owner is replayable");
    assert_eq!(first.0, "agent");
    let (_, mut changes) = relay.watch_owners(&ThreadId::new("t"));
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &tab_ref,
        ScreenTabController::Human
    ));
    let human = changes.try_recv().unwrap();
    assert_eq!(human.owner, BrowserTabOwner::Person);
    assert!(human.sequence > first.1);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &tab_ref,
        ScreenTabController::Human
    ));
    let repeated_human = changes.try_recv().unwrap();
    assert!(repeated_human.sequence > human.sequence);
    let next_tab = tab("env:t", "tab", 2);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &next_tab,
        ScreenTabController::Agent
    ));
    let next = changes.try_recv().unwrap();
    assert!(next.sequence > repeated_human.sequence);
    assert_eq!(next.tab_ref.generation, 2);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &tab_ref,
        ScreenTabController::Human
    ));
    assert!(
        changes.try_recv().is_err(),
        "stale generations cannot overwrite the owner"
    );
    relay.detach(seq);
    let detached =
        owner_for_test(&relay, &ThreadId::new("t")).expect("detached tab remains unknown");
    assert_eq!(detached.0, "unknown");
    assert!(detached.1 > next.sequence);
    let (new_seq, _) = holding(&relay);
    assert!(relay.event_with_controller(
        new_seq,
        &key,
        &next_tab,
        &ScreenTabEventKind::State,
        Some(&ScreenTabReset::Closed),
        Some(&ScreenTabController::Human)
    ));
    let closed = changes.try_recv().unwrap(); // detach's unknown
    assert_eq!(closed.owner, BrowserTabOwner::Indeterminate);
    let closed = changes.try_recv().unwrap();
    assert!(closed.closed && closed.sequence > detached.1);
    assert!(relay.watch_owners(&ThreadId::new("t")).0.is_empty());
}

#[test]
fn changing_between_unknown_controller_values_advances_the_owner_sequence() {
    let relay = relay();
    let (seq, _) = holding(&relay);
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let tab_ref = tab("env:t", "tab", 1);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &tab_ref,
        ScreenTabController::Nobody
    ));
    let first = relay.watch_owners(&ThreadId::new("t")).0[0].sequence;
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &tab_ref,
        ScreenTabController::Unknown("future".into())
    ));
    let second = relay.watch_owners(&ThreadId::new("t")).0[0].sequence;
    assert!(
        second > first,
        "controller changes must advance even when both map to unknown"
    );
}

#[test]
fn repeated_human_reports_advance_and_missing_controller_is_unknown() {
    let relay = relay();
    let (seq, _) = holding(&relay);
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let tab_ref = tab("env:t", "tab", 1);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &tab_ref,
        ScreenTabController::Human
    ));
    let (first, mut changes) = relay.watch_owners(&ThreadId::new("t"));
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &tab_ref,
        ScreenTabController::Human
    ));
    let second = changes.try_recv().expect("the second episode is streamed");
    assert!(second.sequence > first[0].sequence);
    assert!(relay.event_with_controller(
        seq,
        &key,
        &tab_ref,
        &ScreenTabEventKind::State,
        None,
        None
    ));
    let unknown = changes.try_recv().expect("missing controller fails closed");
    assert!(unknown.sequence > second.sequence);
    assert_eq!(
        relay.watch_owners(&ThreadId::new("t")).0[0].owner,
        BrowserTabOwner::Indeterminate
    );
}

#[test]
fn controllerless_new_generation_is_unknown_and_old_events_cannot_restore_it() {
    let relay = relay();
    let (seq, _) = holding(&relay);
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let first = tab("env:t", "tab", 1);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &first,
        ScreenTabController::Agent
    ));
    let second = tab("env:t", "tab", 2);
    assert!(relay.event_with_controller(
        seq,
        &key,
        &second,
        &ScreenTabEventKind::State,
        None,
        None
    ));
    let owner = relay.watch_owners(&ThreadId::new("t")).0.remove(0);
    assert_eq!(owner.owner, BrowserTabOwner::Indeterminate);
    assert_eq!(owner.tab_ref.generation, 2);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &first,
        ScreenTabController::Human
    ));
    assert_eq!(
        relay.watch_owners(&ThreadId::new("t")).0[0].owner,
        BrowserTabOwner::Indeterminate
    );
}

#[test]
fn owner_epoch_stays_stable_across_attachments_and_changes_for_a_new_host() {
    let relay = relay();
    let epoch = relay.owner_epoch().to_owned();
    let (first, _) = holding(&relay);
    relay.detach(first);
    let (_second, _) = holding(&relay);
    assert_eq!(relay.owner_epoch(), epoch);
    assert_ne!(
        TabRelay::with_credential(new_credential()).owner_epoch(),
        epoch
    );
}

#[tokio::test]
async fn a_failed_sink_fences_owners_before_reattachment() {
    let relay = relay();
    let seq = relay.attach(
        ScreenRelayEpoch::new(EPOCH).unwrap(),
        Arc::new(|_, _| false),
    );
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let tab_ref = tab("env:t", "tab", 1);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &tab_ref,
        ScreenTabController::Agent
    ));
    let (_, mut changes) = relay.watch_owners(&ThreadId::new("t"));
    assert!(matches!(
        relay.send(&ThreadId::new("t"), open(), soon()).await,
        TabSend::Unavailable
    ));
    let replay = relay.watch_owners(&ThreadId::new("t")).0;
    assert_eq!(replay[0].owner, BrowserTabOwner::Indeterminate);
    assert_eq!(
        changes.try_recv().unwrap().owner,
        BrowserTabOwner::Indeterminate
    );
    relay.detach(seq);
    let (_next, _) = holding(&relay);
    assert_eq!(
        relay.watch_owners(&ThreadId::new("t")).0[0].owner,
        BrowserTabOwner::Indeterminate
    );
}

#[tokio::test]
async fn failed_cancel_sink_fences_owners() {
    let relay = relay();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = sent.clone();
    let seq = relay.attach(
        ScreenRelayEpoch::new(EPOCH).unwrap(),
        Arc::new(move |frame, gate| {
            if count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                tx.send((frame, gate)).is_ok()
            } else {
                false
            }
        }),
    );
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let tab_ref = tab("env:t", "tab", 1);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &tab_ref,
        ScreenTabController::Agent
    ));
    let task = {
        let relay = relay.clone();
        tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), soon()).await })
    };
    let (mut frame, gate) = rx.recv().await.unwrap();
    assert!(gate.admit(&mut frame).is_some());
    task.abort();
    let _ = task.await;
    assert_eq!(
        relay.watch_owners(&ThreadId::new("t")).0[0].owner,
        BrowserTabOwner::Indeterminate
    );
}

#[test]
fn failed_guide_close_sink_fences_owners() {
    let relay = relay();
    let seq = relay.attach(
        ScreenRelayEpoch::new(EPOCH).unwrap(),
        Arc::new(|_, _| false),
    );
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let tab_ref = tab("env:t", "tab", 1);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &tab_ref,
        ScreenTabController::Agent
    ));
    let guide_id = format!("{EPOCH}.host0123456789abcdef-1:1");
    relay
        .state
        .lock()
        .unwrap()
        .current
        .as_mut()
        .unwrap()
        .open_guides
        .push_back(guide_id.clone());
    relay.close_permission_guide(&guide_id);
    assert_eq!(
        relay.watch_owners(&ThreadId::new("t")).0[0].owner,
        BrowserTabOwner::Indeterminate
    );
}

#[test]
fn closed_tabs_do_not_exhaust_the_live_owner_capacity() {
    let relay = relay();
    let (seq, _) = holding(&relay);
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    for index in 0..=TABS_KEPT {
        let tab_ref = tab("env:t", &format!("tab-{index}"), 1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Agent
        ));
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab_ref,
            &ScreenTabEventKind::State,
            Some(&ScreenTabReset::Closed),
            Some(&ScreenTabController::Agent)
        ));
    }
    let new_tab = tab("env:t", "new-tab", 1);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &new_tab,
        ScreenTabController::Agent
    ));
    let live = relay.watch_owners(&ThreadId::new("t")).0;
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].owner, BrowserTabOwner::Agent);
}

#[test]
fn closed_generation_cannot_be_resurrected_and_live_overflow_fences() {
    let relay = relay();
    let (seq, _) = holding(&relay);
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let closed = tab("env:t", "closed", 1);
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &closed,
        ScreenTabController::Agent
    ));
    assert!(relay.event_with_controller(
        seq,
        &key,
        &closed,
        &ScreenTabEventKind::State,
        Some(&ScreenTabReset::Closed),
        Some(&ScreenTabController::Agent)
    ));
    assert!(report_owner_for_test(
        &relay,
        seq,
        &key,
        &closed,
        ScreenTabController::Agent
    ));
    assert!(relay.watch_owners(&ThreadId::new("t")).0.is_empty());
    for index in 0..=TABS_KEPT {
        let tab_ref = tab("env:t", &format!("live-{index}"), 1);
        assert!(report_owner_for_test(
            &relay,
            seq,
            &key,
            &tab_ref,
            ScreenTabController::Agent
        ));
    }
    let live = relay.watch_owners(&ThreadId::new("t")).0;
    assert!(!live.is_empty());
    assert!(
        live.iter()
            .all(|entry| entry.owner == BrowserTabOwner::Indeterminate)
    );
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn open() -> ScreenTabRequest {
    ScreenTabRequest::Open {
        url: ScreenRelayUrl::new("http://localhost:3000").unwrap(),
    }
}

fn ok() -> ScreenTabOutcome {
    ScreenTabOutcome::Ok {
        tab_ref: None,
        value: None,
        truncated: false,
        receipt: None,
    }
}

#[test]
fn minted_credentials_are_43_base64url_characters_and_differ() {
    let (a, b) = (new_credential(), new_credential());
    assert_ne!(a, b);
    for c in [&a, &b] {
        assert!(
            goat2_contracts::screen_relay::ScreenRelayCredential::new(c.as_str()).is_some(),
            "{c}"
        );
    }
    assert!(!format!("{:?}", TabRelay::with_credential(a.clone())).contains(&a));
}

/// The credential is checked before the version, so a caller without it learns nothing else;
/// a missing or malformed credential is not_authorized (never a parse error).
#[test]
fn attach_checks_the_credential_first_then_the_version() {
    let relay = relay();
    let right = relay.credential_for_host_json().to_owned();
    let wrong = new_credential();
    let cases = [
        (json!({"version":1}), Err(AttachRefusal::NotAuthorized)),
        (
            json!({"version":2,"relayCredential":null}),
            Err(AttachRefusal::NotAuthorized),
        ),
        (
            json!({"version":2,"relayCredential":"short"}),
            Err(AttachRefusal::NotAuthorized),
        ),
        (
            json!({"version":2,"relayCredential":wrong}),
            Err(AttachRefusal::NotAuthorized),
        ),
        (
            json!({"version":256,"relayCredential":wrong}),
            Err(AttachRefusal::NotAuthorized),
        ),
        (
            json!({"version":1,"relayCredential":right}),
            Err(AttachRefusal::VersionUnsupported),
        ),
        (
            json!({"version":"2","relayCredential":right}),
            Err(AttachRefusal::VersionUnsupported),
        ),
        (
            json!({"relayCredential":right}),
            Err(AttachRefusal::VersionUnsupported),
        ),
        (json!({"version":2,"relayCredential":right}), Ok(())),
    ];
    for (frame, expected) in cases {
        assert_eq!(relay.check_attach(&frame), expected, "{frame}");
    }
}

#[tokio::test]
async fn nothing_is_sent_without_an_attachment_or_a_machine_id() {
    let relay = relay();
    assert!(matches!(
        relay.send(&ThreadId::new("t"), open(), soon()).await,
        TabSend::Unavailable
    ));
    let unnamed = Arc::new(TabRelay::with_credential(new_credential()));
    let desktop = FakeDesktop::attach(&unnamed, |_| Some(ok()));
    assert!(matches!(
        unnamed.send(&ThreadId::new("t"), open(), soon()).await,
        TabSend::Unavailable
    ));
    assert!(desktop.requests().is_empty());
}

#[tokio::test]
async fn requests_carry_the_epoch_attachment_and_sequence_and_the_scoped_thread() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, |_| Some(ok()));
    for _ in 0..2 {
        assert!(matches!(
            relay.send(&ThreadId::new("t"), open(), soon()).await,
            TabSend::Answered(ScreenTabOutcome::Ok { .. })
        ));
    }
    let ids: Vec<_> = desktop
        .requests()
        .into_iter()
        .map(|(id, key, _)| (id, key))
        .collect();
    assert_eq!(
        ids,
        vec![
            (
                format!("{EPOCH}.host{}-{}:1", relay.start, desktop.seq),
                "env:t".to_owned()
            ),
            (
                format!("{EPOCH}.host{}-{}:2", relay.start, desktop.seq),
                "env:t".to_owned()
            ),
        ]
    );
}

/// A newer attachment replaces the older: a request in flight on the old one ends without an
/// answer (possibly landed), and a late answer from the old connection is dropped.
#[tokio::test]
async fn a_newer_attachment_ends_the_older_ones_requests_without_an_answer() {
    let relay = relay();
    let old = FakeDesktop::attach(&relay, |_| None);
    let pending = {
        let relay = relay.clone();
        tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), soon()).await })
    };
    while old.requests().is_empty() {
        tokio::task::yield_now().await;
    }
    let new = FakeDesktop::attach(&relay, |_| Some(ok()));
    assert!(matches!(pending.await.unwrap(), TabSend::NoAnswer));
    let (old_id, _, _) = old.requests().remove(0);
    let old_id = ScreenRelayRequestId::new(old_id).unwrap();
    assert!(!relay.reply(old.seq, &old_id, ok()));
    assert!(matches!(
        relay.send(&ThreadId::new("t"), open(), soon()).await,
        TabSend::Answered(_)
    ));
    assert_eq!(new.requests().len(), 1);
    assert!(new.requests()[0].0.contains(&format!("-{}:1", new.seq)));
    relay.detach(old.seq);
    assert!(
        relay.is_attached(),
        "an old connection's close leaves the newer attachment"
    );
    relay.detach(new.seq);
    assert!(!relay.is_attached());
}

#[tokio::test]
async fn a_request_past_its_deadline_ends_without_an_answer_and_is_forgotten() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, |_| None);
    let deadline = Instant::now() + Duration::from_millis(50);
    assert!(matches!(
        relay.send(&ThreadId::new("t"), open(), deadline).await,
        TabSend::NoAnswer
    ));
    let id = ScreenRelayRequestId::new(desktop.requests()[0].0.clone()).unwrap();
    assert!(
        !relay.reply(desktop.seq, &id, ok()),
        "a late answer is dropped"
    );
}

/// The host refuses, before sending, a tab of another thread and a tab the desktop reported
/// closed; an event for a tab of another thread changes nothing.
#[tokio::test]
async fn foreign_and_closed_tabs_are_refused_before_sending() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, |_| Some(ok()));
    let thread = ThreadId::new("t");
    let observe = |tab_ref| ScreenTabRequest::Observe {
        tab_ref,
        limits: None,
        interactive_only: None,
        full_page: None,
        scope: None,
        query: None,
    };
    let refused = |send: TabSend| match send {
        TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => Some(reason),
        _ => None,
    };
    assert_eq!(
        refused(
            relay
                .send(&thread, observe(tab("env:other", "a", 1)), soon())
                .await
        ),
        Some(ScreenTabRefusalReason::NotOwner)
    );
    let key = ScreenRelayThreadKey::new("env:other").unwrap();
    assert!(!relay.event(
        desktop.seq,
        &key,
        &tab("env:t", "a", 1),
        &ScreenTabEventKind::State,
        Some(&ScreenTabReset::Closed)
    ));
    assert!(
        relay
            .send(&thread, observe(tab("env:t", "a", 1)), soon())
            .await
            .is_answered_ok()
    );
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    assert!(relay.event(
        desktop.seq,
        &key,
        &tab("env:t", "a", 1),
        &ScreenTabEventKind::State,
        Some(&ScreenTabReset::Closed)
    ));
    assert_eq!(
        refused(
            relay
                .send(&thread, observe(tab("env:t", "a", 1)), soon())
                .await
        ),
        Some(ScreenTabRefusalReason::TabClosed)
    );
    // Review r1 P2 (df50d014): a close receipt only says the renderer was asked; the tab
    // counts as closed when the desktop's closed event says so, not before.
    let close = ScreenTabRequest::Close {
        tab_ref: tab("env:t", "b", 1),
        by_person: None,
    };
    assert!(relay.send(&thread, close, soon()).await.is_answered_ok());
    assert!(
        relay
            .send(&thread, observe(tab("env:t", "b", 1)), soon())
            .await
            .is_answered_ok()
    );
    assert!(relay.event(
        desktop.seq,
        &key,
        &tab("env:t", "b", 1),
        &ScreenTabEventKind::State,
        Some(&ScreenTabReset::Closed)
    ));
    assert_eq!(
        refused(
            relay
                .send(&thread, observe(tab("env:t", "b", 1)), soon())
                .await
        ),
        Some(ScreenTabRefusalReason::TabClosed)
    );
    assert_eq!(
        desktop.requests().len(),
        3,
        "only the allowed requests left"
    );
}

#[tokio::test]
async fn a_closed_connection_means_nothing_was_sent() {
    let relay = relay();
    relay.attach(
        ScreenRelayEpoch::new(EPOCH).unwrap(),
        Arc::new(|_, _| false),
    );
    assert!(matches!(
        relay.send(&ThreadId::new("t"), open(), soon()).await,
        TabSend::Unavailable
    ));
    assert!(!relay.is_attached());
}

#[tokio::test]
async fn unknown_answers_pass_through_unchanged() {
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, |_| {
        Some(ScreenTabOutcome::Unknown {
            reason: ScreenTabUnknownReason::LostChannel,
        })
    });
    match relay.send(&ThreadId::new("t"), open(), soon()).await {
        TabSend::Answered(outcome) => assert!(!outcome.nothing_sent()),
        other => panic!("{other:?}"),
    }
}

/// A sink that queues frames but never writes them: its gates wait for the test.
type Held = Arc<Mutex<Vec<(HostFrame, WriteGate)>>>;

/// What the socket writer does: pass the gate (stamping budgetMs); the deadline if admitted.
fn admit((mut frame, gate): (HostFrame, WriteGate)) -> Option<(Instant, u32)> {
    let deadline = gate.admit(&mut frame)?;
    let HostFrame::ScreenTabRequest { budget_ms, .. } = frame else {
        unreachable!()
    };
    Some((deadline, budget_ms))
}

fn holding(relay: &Arc<TabRelay>) -> (u64, Held) {
    let gates: Held = Arc::default();
    let held = gates.clone();
    let seq = relay.attach(
        ScreenRelayEpoch::new(EPOCH).unwrap(),
        Arc::new(move |frame, gate| {
            held.lock().unwrap().push((frame, gate));
            true
        }),
    );
    (seq, gates)
}

fn holding_guide(relay: &Arc<TabRelay>, guide: bool) -> (u64, Held) {
    let gates: Held = Arc::default();
    let held = gates.clone();
    let seq = relay.attach_with(
        ScreenRelayEpoch::new(EPOCH).unwrap(),
        Arc::new(move |frame, gate| {
            held.lock().unwrap().push((frame, gate));
            true
        }),
        guide,
    );
    (seq, gates)
}

// ---- Track 6A-2: the agent browser policy on the desktop relay ----

fn browser_policy(
    generation: u64,
    agent_access: bool,
    hosts: &[&str],
) -> goat2_contracts::screen_relay::ScreenBrowserPolicy {
    goat2_contracts::screen_relay::ScreenBrowserPolicy {
        generation,
        agent_access,
        blocked_browser_hosts: hosts.iter().map(|h| (*h).to_owned()).collect(),
        capture_redaction: None,
    }
}

fn holding_caps(relay: &Arc<TabRelay>, blocked_hosts: bool) -> (u64, Held) {
    let gates: Held = Arc::default();
    let held = gates.clone();
    let seq = relay.attach_with_caps(
        ScreenRelayEpoch::new(EPOCH).unwrap(),
        Arc::new(move |frame, gate| {
            held.lock().unwrap().push((frame, gate));
            true
        }),
        false,
        blocked_hosts,
    );
    (seq, gates)
}

fn sent_policies(held: &Held) -> Vec<goat2_contracts::screen_relay::ScreenBrowserPolicy> {
    held.lock()
        .unwrap()
        .iter()
        .filter_map(|(frame, _)| match frame {
            HostFrame::ScreenBrowserPolicy { policy } => Some(policy.clone()),
            HostFrame::ScreenTabRequest { browser_policy, .. } => Some(browser_policy.clone()),
            _ => None,
        })
        .collect()
}

/// A desktop from before the setting refuses a policy with a key it does not know, and with it every tab request.
#[tokio::test]
async fn only_a_desktop_that_reads_the_capture_setting_is_sent_it() {
    use goat2_contracts::browser_capture_redaction::BrowserCaptureRedaction::Off;
    for reads in [false, true] {
        let relay = relay();
        let mut policy = browser_policy(1, true, &[]);
        policy.capture_redaction = Some(Off);
        assert!(relay.set_browser_policy(policy.clone()));
        let held: Held = Arc::default();
        let gates = held.clone();
        relay.attach_desktop(
            ScreenRelayEpoch::new(EPOCH).unwrap(),
            Arc::new(move |frame, gate| {
                gates.lock().unwrap().push((frame, gate));
                true
            }),
            DesktopCaps {
                guide: false,
                blocked_hosts: true,
                tabs_available: true,
                tab_list: false,
                tabs_listed: false,
                capture_redaction: reads,
            },
        );
        policy.generation = 2;
        assert!(relay.set_browser_policy(policy));
        let soon = Instant::now() + Duration::from_millis(50);
        relay.send(&ThreadId::new("t"), open(), soon).await;
        let sent: Vec<_> = sent_policies(&held)
            .into_iter()
            .map(|p| p.capture_redaction)
            .collect();
        assert_eq!(
            sent,
            vec![reads.then_some(Off); 3],
            "attach, change, request"
        );
    }
}

/// A desktop that did not list "blocked_browser_hosts" never gets a request under a restrictive policy (nothing
/// written), except Close, so the host can still tear its agent tabs down; set_browser_policy reports it.
#[tokio::test]
async fn a_restrictive_policy_never_reaches_a_desktop_that_cannot_enforce_it() {
    let relay = relay();
    let (_, held) = holding_caps(&relay, false);
    assert!(!relay.set_browser_policy(browser_policy(1, true, &["example.com"])));
    match relay.send(&ThreadId::new("t"), open(), soon()).await {
        TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
            assert_eq!(reason, ScreenTabRefusalReason::BlockedHostsUnsupported)
        }
        other => panic!("{other:?}"),
    }
    assert!(held.lock().unwrap().is_empty(), "nothing was written");
    let close = ScreenTabRequest::Close {
        tab_ref: tab("env:t", "tab", 1),
        by_person: None,
    };
    let relay2 = relay.clone();
    let pending = tokio::spawn(async move {
        relay2
            .send(
                &ThreadId::new("t"),
                close,
                Instant::now() + Duration::from_millis(200),
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        matches!(
            held.lock().unwrap().first(),
            Some((
                HostFrame::ScreenTabRequest {
                    request: ScreenTabRequest::Close { .. },
                    ..
                },
                _
            ))
        ),
        "Close is still written so the tab can be torn down"
    );
    drop(pending.await);
    assert!(
        relay.set_browser_policy(browser_policy(2, true, &[])),
        "a permissive policy needs no teardown"
    );
}

/// A capable desktop gets the current policy on attach, every change at once, and the same policy on each
/// request frame (cleanup ones included).
#[tokio::test]
async fn a_capable_desktop_gets_the_policy_on_attach_on_change_and_on_every_request() {
    let relay = relay();
    relay.set_browser_policy(browser_policy(3, true, &["example.com"]));
    let (_, held) = holding_caps(&relay, true);
    assert_eq!(
        sent_policies(&held),
        vec![browser_policy(3, true, &["example.com"])]
    );
    assert!(relay.set_browser_policy(browser_policy(4, false, &["example.com"])));
    let relay2 = relay.clone();
    let pending = tokio::spawn(async move {
        relay2
            .send(
                &ThreadId::new("t"),
                open(),
                Instant::now() + Duration::from_millis(200),
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        sent_policies(&held),
        vec![
            browser_policy(3, true, &["example.com"]),
            browser_policy(4, false, &["example.com"]),
            browser_policy(4, false, &["example.com"]),
        ]
    );
    drop(pending.await);
}

fn guide_target() -> PermissionGuideTarget {
    PermissionGuideTarget {
        bundle_path: goat2_contracts::screen_relay::PermissionGuideBundlePath::new(
            "/Applications/GOAT 2 (Dev).app/Contents/Helpers/GOAT 2 Computer Use (Dev).app"
                .to_owned(),
        )
        .unwrap(),
        name: goat2_contracts::screen_relay::PermissionGuideName::new(
            "GOAT 2 Computer Use (Dev)".to_owned(),
        )
        .unwrap(),
    }
}

fn show(relay: &Arc<TabRelay>, deadline: Instant) -> tokio::task::JoinHandle<GuideSend> {
    let relay = relay.clone();
    tokio::spawn(async move {
        relay
            .show_permission_guide(
                PermissionGuidePermission::Accessibility,
                guide_target(),
                deadline,
            )
            .await
    })
}

/// Waits (bounded) until the relay has queued n frames.
async fn queued(gates: &Held, n: usize) {
    for _ in 0..500 {
        if gates.lock().unwrap().len() >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the relay never queued {n} frames");
}

/// C5-44: a guide goes only to an attachment that listed "permission_guide"; without one
/// nothing is queued.
#[tokio::test]
async fn a_guide_is_sent_only_to_a_desktop_that_listed_the_capability() {
    let relay = relay();
    // Not a guide platform (review P2): nothing even for a capable desktop.
    relay
        .guide_platform
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let (capable, gates) = holding_guide(&relay, true);
    assert!(matches!(
        show(&relay, soon()).await.unwrap(),
        GuideSend::Unavailable
    ));
    assert!(
        gates.lock().unwrap().is_empty(),
        "nothing queued off a guide platform"
    );
    relay.detach(capable);
    relay.serve_for_tests();
    assert!(matches!(
        show(&relay, soon()).await.unwrap(),
        GuideSend::Unavailable
    ));
    let (_, gates) = holding_guide(&relay, false);
    assert!(matches!(
        show(&relay, soon()).await.unwrap(),
        GuideSend::Unavailable
    ));
    assert!(gates.lock().unwrap().is_empty(), "nothing queued");
}

/// A shown guide: the gate stamps its budget like a tab request, the answer settles it, and
/// it closes once, on the attachment that showed it.
#[tokio::test]
async fn a_shown_guide_is_stamped_answered_and_closed_once() {
    let relay = relay();
    relay.serve_for_tests();
    let (seq, gates) = holding_guide(&relay, true);
    let shown = show(&relay, soon());
    queued(&gates, 1).await;
    let (mut frame, gate) = gates.lock().unwrap().remove(0);
    assert!(gate.admit(&mut frame).is_some());
    let HostFrame::ShowPermissionGuide {
        id,
        budget_ms,
        deadline_at_ms,
        permission,
        ..
    } = frame
    else {
        panic!("{frame:?}")
    };
    assert!(
        budget_ms >= 1 && deadline_at_ms > 0,
        "the gate stamps the budget"
    );
    assert_eq!(permission, PermissionGuidePermission::Accessibility);
    // A tab answer cannot settle a guide.
    assert!(!relay.reply(seq, &id, ok()));
    assert!(relay.guide_reply(seq, &id, PermissionGuideOutcome::Shown {}));
    let sent = shown.await.unwrap();
    assert_eq!(sent.open_id(), Some(id.as_str()));
    relay.close_permission_guide(id.as_str());
    relay.close_permission_guide(id.as_str());
    let closes: Vec<_> = gates.lock().unwrap().drain(..).collect();
    assert_eq!(closes.len(), 1, "closed once");
    let (mut frame, gate) = closes.into_iter().next().unwrap();
    assert!(gate.admit(&mut frame).is_some());
    assert!(matches!(frame, HostFrame::ClosePermissionGuide { id: closed } if closed == id));
}

/// Refused proves nothing was shown: nothing to close. Written but unanswered may be open:
/// it is closed like a shown one. A close after the attachment was replaced sends nothing.
#[tokio::test]
async fn refused_guides_are_not_closed_and_unanswered_ones_are() {
    let relay = relay();
    relay.serve_for_tests();
    let (seq, gates) = holding_guide(&relay, true);
    let refused = show(&relay, soon());
    queued(&gates, 1).await;
    let (mut frame, gate) = gates.lock().unwrap().remove(0);
    gate.admit(&mut frame).unwrap();
    let HostFrame::ShowPermissionGuide { id, .. } = frame else {
        unreachable!()
    };
    relay.guide_reply(
        seq,
        &id,
        PermissionGuideOutcome::Refused {
            reason: goat2_contracts::screen_relay::PermissionGuideRefusalReason::NotAuthorized,
            nothing_sent: goat2_contracts::screen_relay::NothingSent,
        },
    );
    assert_eq!(refused.await.unwrap().open_id(), None);
    relay.close_permission_guide(id.as_str());
    assert!(gates.lock().unwrap().is_empty(), "nothing to close");

    let unanswered = show(&relay, Instant::now() + Duration::from_secs(2));
    queued(&gates, 1).await;
    let (mut frame, gate) = gates.lock().unwrap().remove(0);
    gate.admit(&mut frame).unwrap();
    let HostFrame::ShowPermissionGuide { id, .. } = frame else {
        unreachable!()
    };
    let sent = unanswered.await.unwrap();
    assert!(matches!(&sent, GuideSend::NoAnswer { .. }), "{sent:?}");
    assert_eq!(sent.open_id(), Some(id.as_str()));
    // A late answer is dropped.
    assert!(!relay.guide_reply(seq, &id, PermissionGuideOutcome::Shown {}));

    let (_, replacement) = holding_guide(&relay, true);
    relay.close_permission_guide(id.as_str());
    assert!(
        replacement.lock().unwrap().is_empty(),
        "never closed on another attachment"
    );
}

/// host_status.computerUsePermissionGuide: only while the relay serves and the attached
/// desktop listed "permission_guide".
#[test]
fn the_guide_is_advertised_only_with_a_capable_desktop_attached() {
    let relay = Arc::new(TabRelay::with_credential(new_credential()));
    relay.serve_for_tests();
    assert!(!relay.serves_permission_guide(), "no desktop");
    let (plain, _) = holding_guide(&relay, false);
    assert!(
        !relay.serves_permission_guide(),
        "a desktop without the capability"
    );
    relay.detach(plain);
    let (capable, _) = holding_guide(&relay, true);
    assert!(relay.serves_permission_guide());
    relay.detach(capable);
    assert!(!relay.serves_permission_guide(), "detached");
}

/// Review P1 (9741043c): a request still queued when its deadline passes is never written
/// and ends NotSent; its gate refuses the writer afterwards.
#[tokio::test]
async fn a_request_still_queued_at_its_deadline_is_never_written() {
    let relay = relay();
    let (_, gates) = holding(&relay);
    let deadline = Instant::now() + Duration::from_millis(50);
    assert!(matches!(
        relay.send(&ThreadId::new("t"), open(), deadline).await,
        TabSend::NotSent
    ));
    let gate = gates.lock().unwrap().pop().unwrap();
    assert!(admit(gate).is_none());
}

/// A queued request whose attachment is replaced before it is written ends NotSent, and the
/// old connection's writer can no longer write it; an already written one ends NoAnswer.
#[tokio::test]
async fn replacement_settles_unwritten_requests_as_not_sent_and_written_ones_as_no_answer() {
    let relay = relay();
    let (_, gates) = holding(&relay);
    let send = |relay: &Arc<TabRelay>| {
        let relay = relay.clone();
        tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), soon()).await })
    };
    let unwritten = send(&relay);
    let written = send(&relay);
    while gates.lock().unwrap().len() < 2 {
        tokio::task::yield_now().await;
    }
    let second = gates.lock().unwrap().pop().unwrap();
    assert!(admit(second).is_some());
    let _new = FakeDesktop::attach(&relay, |_| None);
    assert!(matches!(unwritten.await.unwrap(), TabSend::NotSent));
    assert!(matches!(written.await.unwrap(), TabSend::NoAnswer));
    assert!(admit(gates.lock().unwrap().pop().unwrap()).is_none());
}

/// A stopped cell drops its wait: the request is taken off the attachment, so an unwritten
/// one is never written and a late answer to a written one is dropped.
#[tokio::test]
async fn a_dropped_wait_takes_its_request_off_the_attachment() {
    let relay = relay();
    let (seq, gates) = holding(&relay);
    let waiting = {
        let relay = relay.clone();
        tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), soon()).await })
    };
    while gates.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    waiting.abort();
    let _ = waiting.await;
    assert!(admit(gates.lock().unwrap().pop().unwrap()).is_none());
    let id = ScreenRelayRequestId::new(format!("{EPOCH}.host{}-{seq}:1", relay.start)).unwrap();
    assert!(!relay.reply(seq, &id, ok()));
}

/// P0-01.2 (GOAT 1 #1303): a stopped cell whose request was already written tells the
/// desktop, once, not to start the rest of it; one never written sends nothing.
#[tokio::test]
async fn a_dropped_wait_on_a_written_request_sends_one_cancel() {
    let relay = relay();
    let (_seq, gates) = holding(&relay);
    let spawn = |relay: &Arc<TabRelay>| {
        let relay = relay.clone();
        tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), soon()).await })
    };
    let written = spawn(&relay);
    while gates.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    let (mut frame, gate) = gates.lock().unwrap().pop().unwrap();
    let HostFrame::ScreenTabRequest { id, .. } = &frame else {
        unreachable!()
    };
    let written_id = id.clone();
    assert!(gate.admit(&mut frame).is_some(), "the request was written");
    written.abort();
    let _ = written.await;
    let unwritten = spawn(&relay);
    while gates.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    unwritten.abort();
    let _ = unwritten.await;
    let mut held = gates.lock().unwrap();
    let cancels: Vec<usize> = held
        .iter()
        .enumerate()
        .filter(|(_, (frame, _))| matches!(frame, HostFrame::ScreenTabCancel { .. }))
        .map(|(at, _)| at)
        .collect();
    assert_eq!(cancels.len(), 1, "one cancel, for the written request only");
    let (mut cancel, gate) = held.remove(cancels[0]);
    let HostFrame::ScreenTabCancel { id } = &cancel else {
        unreachable!()
    };
    assert_eq!(id, &written_id);
    assert!(
        gate.admit(&mut cancel).is_some(),
        "the cancel goes to the attachment the request was written to"
    );
}

/// Review P2: a generation older than one an event showed is refused before sending.
#[tokio::test]
async fn a_replaced_page_makes_older_generations_stale_before_sending() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, |_| Some(ok()));
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    assert!(relay.event(
        desktop.seq,
        &key,
        &tab("env:t", "a", 2),
        &ScreenTabEventKind::State,
        Some(&ScreenTabReset::GuestReplaced)
    ));
    let observe = |generation| ScreenTabRequest::Observe {
        tab_ref: tab("env:t", "a", generation),
        limits: None,
        interactive_only: None,
        full_page: None,
        scope: None,
        query: None,
    };
    assert!(matches!(
        relay.send(&ThreadId::new("t"), observe(1), soon()).await,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::StaleGeneration,
            ..
        })
    ));
    assert!(
        relay
            .send(&ThreadId::new("t"), observe(2), soon())
            .await
            .is_answered_ok()
    );
    assert_eq!(desktop.requests().len(), 1);
}

/// Round 2 split (05a7a2cd): with the switch off no desktop attaches, even with the right
/// credential, and the answer says so before anything else is checked.
#[test]
fn a_switched_off_relay_refuses_every_attach() {
    let relay = TabRelay::with_credential(new_credential()).disabled();
    let right = relay.credential_for_host_json().to_owned();
    for frame in [json!({"version":2,"relayCredential":right}), json!({})] {
        assert_eq!(relay.check_attach(&frame), Err(AttachRefusal::Disabled));
    }
    assert!(!TabPort::enabled(&relay));
    assert_eq!(AttachRefusal::Disabled.reason(), "not_available");
}

/// The writer stamps budgetMs with the time the cell has left when it admits the frame.
#[tokio::test]
async fn the_gate_stamps_the_time_left_into_the_frame() {
    let relay = relay();
    let (_, gates) = holding(&relay);
    let deadline = Instant::now() + Duration::from_secs(5);
    let waiting = {
        let relay = relay.clone();
        tokio::spawn(async move { relay.send(&ThreadId::new("t"), open(), deadline).await })
    };
    while gates.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    let (admitted_until, budget) = admit(gates.lock().unwrap().pop().unwrap()).unwrap();
    assert_eq!(admitted_until, deadline);
    assert!((4_000..=5_000).contains(&budget), "{budget}");
    waiting.abort();
}

/// Review r2 P2 (05a7a2cd): a page replaced while the request waited in the queue is refused
/// at write admission; nothing is written.
#[tokio::test]
async fn a_tab_gone_stale_while_queued_is_refused_before_writing() {
    let relay = relay();
    let (seq, gates) = holding(&relay);
    let waiting = {
        let relay = relay.clone();
        tokio::spawn(async move {
            let observe = ScreenTabRequest::Observe {
                tab_ref: tab("env:t", "a", 1),
                limits: None,
                interactive_only: None,
                full_page: None,
                scope: None,
                query: None,
            };
            relay.send(&ThreadId::new("t"), observe, soon()).await
        })
    };
    while gates.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    assert!(relay.event(
        seq,
        &key,
        &tab("env:t", "a", 2),
        &ScreenTabEventKind::State,
        Some(&ScreenTabReset::GuestReplaced)
    ));
    assert!(admit(gates.lock().unwrap().pop().unwrap()).is_none());
    assert!(matches!(
        waiting.await.unwrap(),
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::StaleGeneration,
            ..
        })
    ));
}
/// Review r1 P1 (df50d014): two host starts never produce the same request id for one
/// desktop epoch, so a restarted host cannot get an earlier start's receipt back.
#[tokio::test]
async fn each_host_start_names_its_own_request_ids() {
    let (first, second) = (relay(), relay());
    let a = FakeDesktop::attach(&first, |_| Some(ok()));
    let b = FakeDesktop::attach(&second, |_| Some(ok()));
    first.send(&ThreadId::new("t"), open(), soon()).await;
    second.send(&ThreadId::new("t"), open(), soon()).await;
    let (id_a, id_b) = (a.requests()[0].0.clone(), b.requests()[0].0.clone());
    assert_ne!(id_a, id_b);
    assert!(
        id_a.ends_with("-1:1") && id_b.ends_with("-1:1"),
        "{id_a} {id_b}"
    );
    assert_ne!(first.start, second.start);
}

/// Review r1 P2 (df50d014): a receipt lookup's answer names the id it asked about and is
/// kept; a receipt naming any other id becomes unknown.
#[tokio::test]
async fn a_receipt_lookup_keeps_the_receipt_it_asked_for() {
    use goat2_contracts::screen_relay::{ScreenTabReceipt, ScreenTabReceiptKind};
    let asked = format!("{EPOCH}.host0123456789abcdef-1:7");
    let answer = asked.clone();
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, move |_| {
        Some(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: None,
            truncated: false,
            receipt: Some(ScreenTabReceipt {
                kind: ScreenTabReceiptKind::Dispatched,
                request_id: ScreenRelayRequestId::new(answer.clone()).unwrap(),
            }),
        })
    });
    let lookup = ScreenTabRequest::Receipt {
        request_id: ScreenRelayRequestId::new(asked).unwrap(),
    };
    assert!(
        relay
            .send(&ThreadId::new("t"), lookup, soon())
            .await
            .is_answered_ok()
    );
    // The same receipt on a navigate (whose own id differs) is not this request's.
    assert!(matches!(
        relay.send(&ThreadId::new("t"), open(), soon()).await,
        TabSend::Answered(ScreenTabOutcome::Unknown { .. })
    ));
}

/// The gate stamps the absolute deadline on this machine's clock beside the budget.
#[tokio::test]
async fn the_gate_stamps_the_absolute_deadline() {
    let relay = relay();
    let (_, gates) = holding(&relay);
    let waiting = {
        let relay = relay.clone();
        tokio::spawn(async move {
            relay
                .send(
                    &ThreadId::new("t"),
                    open(),
                    Instant::now() + Duration::from_secs(5),
                )
                .await
        })
    };
    while gates.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    let (mut frame, gate) = gates.lock().unwrap().pop().unwrap();
    let wall = |at: std::time::SystemTime| {
        at.duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    let before = wall(std::time::SystemTime::now());
    gate.admit(&mut frame).unwrap();
    let HostFrame::ScreenTabRequest {
        deadline_at_ms,
        budget_ms,
        ..
    } = frame
    else {
        unreachable!()
    };
    assert!(
        deadline_at_ms >= before + u64::from(budget_ms) - 5,
        "{deadline_at_ms} {before} {budget_ms}"
    );
    assert!(
        deadline_at_ms <= before + 5_100,
        "{deadline_at_ms} {before}"
    );
    waiting.abort();
}

/// Owner 2026-12-01: on by default on macOS (GOAT 2 Dev), GOAT2_SCREEN_RELAY=0 is the off
/// switch, =1 turns it on elsewhere.
#[test]
fn the_relay_switch_defaults_on_for_macos_and_the_env_overrides() {
    for (value, macos, on) in [
        (None, true, true),
        (None, false, false),
        (Some("0"), true, false),
        (Some("1"), false, true),
        (Some("yes"), true, true),
        (Some("yes"), false, false),
    ] {
        assert_eq!(relay_switch(value, macos), on, "{value:?} {macos}");
    }
}

/// host_status.screenRelayReady follows the attachment: attach and detach wake the feed.
#[test]
fn attaching_and_detaching_wake_the_host_status_feed() {
    let relay = TabRelay::with_credential(new_credential());
    let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = woken.clone();
    relay.set_on_change(Box::new(move || {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    let seq = relay.attach(ScreenRelayEpoch::new(EPOCH).unwrap(), Arc::new(|_, _| true));
    assert!(relay.is_attached());
    assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 1);
    relay.detach(seq);
    assert!(!relay.is_attached());
    assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 2);
    relay.detach(seq);
    assert_eq!(
        woken.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "a stale detach changes nothing"
    );
}

#[tokio::test]
async fn closed_or_stale_tab_is_refused_pre_send_for_click_and_screenshot() {
    use goat2_contracts::screen_relay::{ScreenRelaySelector, ScreenTabTarget};
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, |_| Some(ok()));
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    // Record generation 2 (open) then closed on tab-1, and generation 3 on tab-2.
    assert!(relay.event(
        desktop.seq,
        &key,
        &tab("env:t", "tab-1", 2),
        &ScreenTabEventKind::State,
        Some(&ScreenTabReset::Closed),
    ));
    assert!(relay.event(
        desktop.seq,
        &key,
        &tab("env:t", "tab-2", 3),
        &ScreenTabEventKind::State,
        Some(&ScreenTabReset::GuestReplaced),
    ));
    let click = ScreenTabRequest::Click {
        tab_ref: tab("env:t", "tab-1", 2),
        target: ScreenTabTarget::Selector {
            selector: ScreenRelaySelector::new("button").unwrap(),
        },
        button: None,
        count: None,
        modifiers: None,
        checked: None,
        timeout_ms: None,
    };
    let shot = ScreenTabRequest::Screenshot {
        full_page: None,
        native_pixels: None,
        tab_ref: tab("env:t", "tab-2", 2),
        region: None,
        format: None,
        quality: None,
    };
    let r1 = relay.send(&ThreadId::new("t"), click, soon()).await;
    assert!(
        matches!(
            r1,
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::TabClosed,
                ..
            })
        ),
        "{r1:?}"
    );
    let r2 = relay.send(&ThreadId::new("t"), shot, soon()).await;
    assert!(
        matches!(
            r2,
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::StaleGeneration,
                ..
            })
        ),
        "{r2:?}"
    );
    assert!(
        desktop.requests().is_empty(),
        "neither closed nor stale request may leave the host"
    );
}

#[test]
fn supported_relay_os_includes_macos_windows_and_linux() {
    assert!(is_supported_relay_os("macos"));
    assert!(is_supported_relay_os("windows"));
    assert!(is_supported_relay_os("linux"));
    assert!(!is_supported_relay_os("freebsd"));
}

/// #7090: updating capabilities in place on the same attachment & epoch toggles `tabs_available`
/// and wakes `on_change` WITHOUT dropping pending written requests, poisoning live tab owners,
/// or orphaning open permission guides.
#[tokio::test]
async fn update_attachment_caps_preserves_pending_requests_owners_and_guides() {
    let relay = Arc::new(relay());
    let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let woken_ref = woken.clone();
    relay.set_on_change(Box::new(move || {
        woken_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));

    let written_ids: Arc<Mutex<Vec<String>>> = Arc::default();
    let closed_guides: Arc<Mutex<Vec<String>>> = Arc::default();
    let (frame_tx, mut frame_rx) = tokio::sync::mpsc::unbounded_channel::<(HostFrame, WriteGate)>();
    let ids_ref = written_ids.clone();
    let closed_ref = closed_guides.clone();
    let writer = tokio::spawn(async move {
        while let Some((mut frame, gate)) = frame_rx.recv().await {
            if gate.admit(&mut frame).is_some() {
                match frame {
                    HostFrame::ScreenTabRequest { id, .. }
                    | HostFrame::ShowPermissionGuide { id, .. } => {
                        ids_ref.lock().unwrap().push(id.as_str().to_owned());
                    }
                    HostFrame::ClosePermissionGuide { id } => {
                        closed_ref.lock().unwrap().push(id.as_str().to_owned());
                    }
                    _ => {}
                }
            }
        }
    });
    let epoch = ScreenRelayEpoch::new(EPOCH).unwrap();
    let sink: RelaySink = Arc::new(move |frame, gate| frame_tx.send((frame, gate)).is_ok());
    let seq = relay.attach_with_tab_availability(epoch.clone(), sink, true, true, true);
    assert!(relay.is_attached());
    assert!(relay.tabs_available());
    assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 1);

    // 1. Record a live agent-owned tab.
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    let live_tab = tab("env:t", "tab-live", 1);
    assert!(relay.event_with_controller(
        seq,
        &key,
        &live_tab,
        &ScreenTabEventKind::State,
        None,
        Some(&ScreenTabController::Agent),
    ));

    // 2. Open a permission guide and mark it shown so it is tracked in open_guides.
    let relay_guide = relay.clone();
    let guide_task = tokio::spawn(async move {
        relay_guide
            .show_permission_guide(
                PermissionGuidePermission::Accessibility,
                PermissionGuideTarget {
                    bundle_path: goat2_contracts::screen_relay::PermissionGuideBundlePath::new(
                        "/Applications/GOAT.app",
                    )
                    .unwrap(),
                    name: goat2_contracts::screen_relay::PermissionGuideName::new("GOAT").unwrap(),
                },
                soon(),
            )
            .await
    });
    while written_ids.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    let guide_id = written_ids.lock().unwrap()[0].clone();
    assert!(relay.guide_reply(
        seq,
        &ScreenRelayRequestId::new(guide_id.clone()).unwrap(),
        PermissionGuideOutcome::Shown {},
    ));
    assert_eq!(guide_task.await.unwrap().open_id(), Some(guide_id.as_str()));

    // 3. Start an in-flight written tab request.
    let relay_req = relay.clone();
    let req_task = tokio::spawn(async move {
        relay_req
            .send(&ThreadId::new("t"), ScreenTabRequest::ListTabs {}, soon())
            .await
    });
    while written_ids.lock().unwrap().len() < 2 {
        tokio::task::yield_now().await;
    }
    let req_id = written_ids.lock().unwrap()[1].clone();

    // 4. Flip tabs_available -> false in place on the same (seq, epoch).
    assert!(relay.update_attachment_caps(seq, &epoch, true, true, false));
    assert!(relay.is_attached());
    assert!(!relay.tabs_available());
    assert!(relay.serves_permission_guide());
    assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 2);

    // 5. Existing owner was NOT poisoned to Indeterminate.
    let (owners, _) = relay.watch_owners(&ThreadId::new("t"));
    assert_eq!(owners.len(), 1);
    assert_eq!(owners[0].owner, BrowserTabOwner::Agent);

    // 6. Pending written request STILL accepts its reply (never dropped as NoAnswer).
    assert!(relay.reply(seq, &ScreenRelayRequestId::new(req_id).unwrap(), ok(),));
    assert!(req_task.await.unwrap().is_answered_ok());

    // 7. New tab send while tabs_available == false returns Unavailable without writing.
    let unavail = relay
        .send(&ThreadId::new("t"), ScreenTabRequest::ListTabs {}, soon())
        .await;
    assert!(matches!(unavail, TabSend::Unavailable), "{unavail:?}");

    // 8. Open permission guide was NOT dropped and can still be closed.
    relay.close_permission_guide(&guide_id);
    while closed_guides.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    assert_eq!(*closed_guides.lock().unwrap(), vec![guide_id]);

    // 9. Wrong epoch or stale seq returns false without mutating current attachment.
    let other_epoch = ScreenRelayEpoch::new("fedcba9876543210fedcba9876543210").unwrap();
    assert!(!relay.update_attachment_caps(seq, &other_epoch, true, true, true));
    assert!(!relay.update_attachment_caps(seq + 1, &epoch, true, true, true));
    assert!(!relay.tabs_available());

    // 10. Flipping tabs_available -> true restores availability and wakes on_change.
    assert!(relay.update_attachment_caps(seq, &epoch, true, true, true));
    assert!(relay.tabs_available());
    assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 3);
    writer.abort();
}

impl TabSend {
    fn is_answered_ok(&self) -> bool {
        matches!(self, TabSend::Answered(ScreenTabOutcome::Ok { .. }))
    }
}

fn claim_request(tab_id: &str) -> ScreenTabRequest {
    serde_json::from_value(
        json!({"op": "claim_external_tab", "engine": "builtin", "tabId": tab_id}),
    )
    .unwrap()
}

fn answers_ok(_: &ScreenTabRequest) -> Option<ScreenTabOutcome> {
    Some(ScreenTabOutcome::Ok {
        tab_ref: None,
        value: None,
        truncated: false,
        receipt: None,
    })
}

/// A claim borrows a person's tab until its run ends, so one that belongs to no live run would never be given back.
#[tokio::test]
async fn a_claim_reaches_the_desktop_only_for_a_run_that_has_not_finished() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, answers_ok);
    let thread = ThreadId::new("t");
    let expired = |sent: &TabSend| {
        matches!(
            sent,
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Expired,
                ..
            })
        )
    };
    // Outside a run (a direct cell) nothing would ever end the claim.
    let sent = relay.send(&thread, claim_request("a"), soon()).await;
    assert!(expired(&sent), "{sent:?}");
    // A run that claimed nothing has nothing to give back.
    assert!(relay.finish_run(&thread, "run-0").is_none());

    let claim = || relay.send(&thread, claim_request("a"), soon());
    let sent = super::super::claim_run::scope("run-1", claim()).await;
    assert!(
        matches!(sent, TabSend::Answered(ScreenTabOutcome::Ok { .. })),
        "{sent:?}"
    );
    let through = relay
        .finish_run(&thread, "run-1")
        .expect("the thread may hold a claimed tab");
    assert_eq!(through.as_str(), desktop.requests()[0].0);

    // The cell was still on its way when its run finished.
    let sent = super::super::claim_run::scope("run-1", claim()).await;
    assert!(expired(&sent), "{sent:?}");
    assert_eq!(desktop.requests().len(), 1);

    relay.release_claims(&thread, through.clone()).await;
    let (_, _, release) = desktop.requests().pop().unwrap();
    assert_eq!(release, ScreenTabRequest::ReleaseClaimedTabs { through });
    // Other threads and later runs are not affected.
    let sent = super::super::claim_run::scope("run-2", claim()).await;
    assert!(
        matches!(sent, TabSend::Answered(ScreenTabOutcome::Ok { .. })),
        "{sent:?}"
    );
    assert!(relay.finish_run(&ThreadId::new("other"), "run-3").is_none());
    assert!(relay.finish_run(&thread, "run-2").is_some());
}

/// A desktop ends the claims of a connection with it, so a run that finishes while detached has nothing to send.
#[tokio::test]
async fn a_run_that_finishes_without_a_desktop_releases_nothing() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, answers_ok);
    let thread = ThreadId::new("t");
    let claim = relay.send(&thread, claim_request("a"), soon());
    super::super::claim_run::scope("run-1", claim).await;
    relay.detach(desktop.seq);
    assert!(relay.finish_run(&thread, "run-1").is_none());
}

/// Until the desktop confirms, the thread may still hold the tab: its next run releases again, claim or not.
#[tokio::test]
async fn a_release_the_desktop_did_not_confirm_is_sent_again_after_the_next_run() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, |request| match request {
        ScreenTabRequest::ReleaseClaimedTabs { .. } => Some(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::Unavailable,
            receipt: None,
            diagnostic: None,
        }),
        other => answers_ok(other),
    });
    let thread = ThreadId::new("t");
    let claim = relay.send(&thread, claim_request("a"), soon());
    super::super::claim_run::scope("run-1", claim).await;
    let through = relay.finish_run(&thread, "run-1").unwrap();
    relay.release_claims(&thread, through).await;
    assert_eq!(desktop.requests().len(), 2);
    assert!(relay.finish_run(&thread, "run-2").is_some());
}
