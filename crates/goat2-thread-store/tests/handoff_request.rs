//! Lane P3-V stage 0: a `handoff` request must say what it holds (and only it may), is counted
//! and docked like `signin`, and closes on accept / cancel / expired / withdrawn.

mod common;

use common::*;
use goat2_thread_store::contract::*;

fn handoff_request(id: &str, kind: RequestKind, handoff: Option<RequestHandoff>) -> LogEvent {
    LogEvent::RequestOpened(RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: RequestId::new(id),
        run_id: None,
        item_id: None,
        kind,
        summary: "Finish a step in Sign in".into(),
        options: None,
        recommended: None,
        context: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: Some("2026-11-30T00:30:00.000Z".into()),
        secret: None,
        handoff,
        code_cell_approval: None,
    })
}

fn tab() -> RequestHandoff {
    serde_json::from_value(serde_json::json!({
        "target": {"kind": "browser", "tabId": "tab-1"},
        "title": "Finish a step in Sign in",
        "location": "The agent's browser tab on this environment.",
    }))
    .unwrap()
}

#[test]
fn a_handoff_request_must_carry_what_it_holds_and_only_it_may() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    assert!(
        store
            .append(&t, vec![handoff_request("h0", RequestKind::Handoff, None)])
            .is_err(),
        "kind handoff without handoff"
    );
    assert!(
        store
            .append(
                &t,
                vec![handoff_request("q0", RequestKind::Signin, Some(tab()))]
            )
            .is_err(),
        "handoff on another kind"
    );
    let out = store
        .append(
            &t,
            vec![handoff_request("h1", RequestKind::Handoff, Some(tab()))],
        )
        .unwrap();
    assert_eq!(out.card.open_asks, 1, "counted like signin");
    assert_eq!(out.card.status, ThreadStatus::NeedsYou);
    assert_eq!(
        out.card.needs_you.as_ref().map(|n| n.kind.clone()),
        Some(RequestKind::Handoff)
    );
    assert_eq!(out.fold.open_requests[0].handoff, Some(tab()));
    let (replayed, _) = replay(dir.path(), "t");
    assert!(same_card(&replayed, &out.card));
    // Handed back closes it.
    let out = store
        .append(&t, vec![resolved("h1", RequestOutcome::Accept)])
        .unwrap();
    assert!(out.fold.open_requests.is_empty());
    assert_eq!(out.card.open_asks, 0);
}

#[test]
fn a_handoff_closes_on_each_of_its_outcomes() {
    for outcome in [
        RequestOutcome::Accept,
        RequestOutcome::Cancel,
        RequestOutcome::Expired,
        RequestOutcome::Withdrawn,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let t = tid("t");
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
        store
            .append(
                &t,
                vec![handoff_request("h", RequestKind::Handoff, Some(tab()))],
            )
            .unwrap();
        let out = store
            .append(&t, vec![resolved("h", outcome.clone())])
            .unwrap();
        assert!(out.fold.open_requests.is_empty(), "{outcome:?}");
        assert_eq!(out.card.open_asks, 0, "{outcome:?}");
    }
}

#[test]
fn a_handoff_target_of_a_newer_kind_is_never_written() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    // `phone` became a known kind (`HandoffTargetKnown::Phone`); this kind stays unknown to this build.
    let unknown: RequestHandoff = serde_json::from_value(serde_json::json!({
        "target": {"kind": "watch", "watchId": "watch-1"},
        "title": "Finish a step on your watch",
        "location": "The watch paired with this environment.",
    }))
    .unwrap();
    assert!(
        matches!(unknown.target, HandoffTarget::Unknown(_)),
        "the test needs a kind this build does not know: {:?}",
        unknown.target
    );
    let newer_need = RequestHandoff {
        need: Some(HandoffNeed::Unknown("retina_scan".into())),
        ..tab()
    };
    for (handoff, field) in [
        (unknown, "handoff.target.kind"),
        (newer_need, "handoff.need"),
    ] {
        let line = handoff_request("h", RequestKind::Handoff, Some(handoff));
        let error = store.append(&t, vec![line]).unwrap_err().to_string();
        assert!(error.contains(field), "{error}");
    }
}
