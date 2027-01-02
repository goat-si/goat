use super::*;
use serde_json::json;

const PROFILE: &str = "chrome:work";

fn noise(profile: &str) -> ChromeBridgeEvent {
    cdp(profile, 1, "Network.dataReceived", json!({}))
}

fn cdp(profile: &str, tab_id: i64, method: &str, params: Value) -> ChromeBridgeEvent {
    ChromeBridgeEvent::CdpEvent {
        profile_key: profile.to_owned(),
        tab_id,
        session_id: None,
        method: method.to_owned(),
        params,
    }
}

fn yielded(profile: &str, tab_id: i64) -> ChromeBridgeEvent {
    ChromeBridgeEvent::HumanYield {
        profile_key: profile.to_owned(),
        tab_id,
        reason: "trusted_click".to_owned(),
        at_ms: 0,
    }
}

fn resumed(tab_id: i64) -> ChromeBridgeEvent {
    ChromeBridgeEvent::HumanResume {
        profile_key: PROFILE.to_owned(),
        tab_id,
    }
}

fn detached(tab_id: i64, reason: ChromeDetachReason) -> ChromeBridgeEvent {
    ChromeBridgeEvent::CdpDetach {
        profile_key: PROFILE.to_owned(),
        tab_id,
        reason,
    }
}

fn name(event: &ChromeBridgeEvent) -> String {
    match event {
        ChromeBridgeEvent::CdpEvent { tab_id, method, .. } => format!("{method}@{tab_id}"),
        ChromeBridgeEvent::CdpDetach { tab_id, reason, .. } => format!("{reason:?}@{tab_id}"),
        ChromeBridgeEvent::HumanYield { tab_id, .. } => format!("yield@{tab_id}"),
        ChromeBridgeEvent::HumanResume { tab_id, .. } => format!("resume@{tab_id}"),
        ChromeBridgeEvent::TabRemoved { tab_id, .. } => format!("removed@{tab_id}"),
        other => format!("{other:?}"),
    }
}

async fn gap(events: &mut ReconciledEvents) -> (u64, Vec<String>) {
    match events.next().await {
        Some(BridgeDelivery::Gap { missed, replay }) => (missed, replay.iter().map(name).collect()),
        other => panic!("expected a gap, got {other:?}"),
    }
}

#[tokio::test]
async fn a_slow_subscriber_gets_back_every_state_it_missed_and_only_those() {
    let bus = EventBus::new();
    // Before the subscription: not this subscriber's to miss.
    bus.emit(yielded(PROFILE, 90));
    let mut events = bus.subscribe_reconciled(PROFILE);
    bus.emit(yielded(PROFILE, 1));
    assert!(matches!(
        events.next().await,
        Some(BridgeDelivery::Event(ChromeBridgeEvent::HumanYield {
            tab_id: 1,
            ..
        }))
    ));

    bus.emit(yielded(PROFILE, 2));
    bus.emit(resumed(2));
    bus.emit(detached(3, ChromeDetachReason::CanceledByUser));
    bus.emit(detached(3, ChromeDetachReason::TargetClosed));
    bus.emit(cdp(
        PROFILE,
        4,
        "Page.javascriptDialogOpening",
        json!({"type": "alert"}),
    ));
    bus.emit(cdp(
        PROFILE,
        4,
        "Target.attachedToTarget",
        json!({"sessionId": "S1"}),
    ));
    bus.emit(cdp(
        PROFILE,
        4,
        "Target.attachedToTarget",
        json!({"sessionId": "S2"}),
    ));
    bus.emit(yielded(PROFILE, 5));
    bus.emit(ChromeBridgeEvent::TabRemoved {
        profile_key: PROFILE.to_owned(),
        tab_id: 5,
    });
    bus.emit(yielded("chrome:home", 6));
    let states = 10;
    for _ in 0..EVENT_CHANNEL_CAPACITY {
        bus.emit(noise(PROFILE));
    }

    let (missed, replay) = gap(&mut events).await;
    assert_eq!(missed, states);
    assert_eq!(
        replay,
        [
            "resume@2",
            // The user cancel survives the later renderer swap.
            "CanceledByUser@3",
            "TargetClosed@3",
            "Page.javascriptDialogOpening@4",
            "Target.attachedToTarget@4",
            "Target.attachedToTarget@4",
            "removed@5",
        ]
    );

    // The retained events still arrive, and the next gap starts after what was already told.
    assert!(matches!(
        events.next().await,
        Some(BridgeDelivery::Event(_))
    ));
    bus.emit(resumed(1));
    for _ in 0..EVENT_CHANNEL_CAPACITY {
        bus.emit(noise(PROFILE));
    }
    assert_eq!(gap(&mut events).await.1, ["resume@1"]);
}

#[tokio::test]
async fn a_burst_within_the_capacity_loses_nothing() {
    let bus = EventBus::new();
    let mut events = bus.subscribe_reconciled(PROFILE);
    for _ in 0..EVENT_CHANNEL_CAPACITY {
        bus.emit(noise(PROFILE));
    }
    for _ in 0..EVENT_CHANNEL_CAPACITY {
        assert!(matches!(
            events.next().await,
            Some(BridgeDelivery::Event(_))
        ));
    }
    drop(bus);
    assert!(events.next().await.is_none(), "the broker is gone");
}

#[test]
fn child_session_churn_never_evicts_a_tabs_control_state() {
    let mut ledger = Ledger::default();
    ledger.record(&yielded(PROFILE, 1));
    for n in 0..MAX_CHILD_SESSIONS * 3 {
        ledger.record(&cdp(
            PROFILE,
            2,
            "Target.attachedToTarget",
            json!({"sessionId": format!("S{n}")}),
        ));
    }
    assert!(ledger.children.len() <= MAX_CHILD_SESSIONS);
    let states = ledger.changed_between(PROFILE, 0, ledger.sent);
    assert_eq!(states.first().map(name).as_deref(), Some("yield@1"));
}

#[test]
fn a_replayed_update_keeps_the_window_state_that_a_later_one_leaves_out() {
    let mut ledger = Ledger::default();
    for minimized in [Some(true), None] {
        ledger.record(&ChromeBridgeEvent::TabUpdated {
            profile_key: PROFILE.to_owned(),
            tab_id: 1,
            url: None,
            title: None,
            status: None,
            discarded: false,
            minimized,
            sensitive: false,
        });
    }
    let states = ledger.changed_between(PROFILE, 0, ledger.sent);
    assert!(matches!(
        states[..],
        [ChromeBridgeEvent::TabUpdated {
            minimized: Some(true),
            ..
        }]
    ));
}
