//! Push budget contract (lane goat2_perf_host_push): bounds and the opt-ins' wire shape.

use goat2_contracts::*;
use serde_json::{Value, json};

fn frame(v: Value) -> Result<ClientFrame, String> {
    serde_json::from_value(v).map_err(|e| e.to_string())
}

#[test]
fn subscribe_cards_without_options_is_unchanged() {
    let v = json!({"type":"subscribe_cards","subId":"c","after":null,"includeRemote":true});
    let f = frame(v.clone()).unwrap();
    assert!(matches!(
        &f,
        ClientFrame::SubscribeCards { options: None, .. }
    ));
    assert_eq!(
        serde_json::to_value(&f).unwrap(),
        v,
        "no options key appears"
    );
}

#[test]
fn options_are_absent_only_and_closed() {
    let base = json!({"type":"subscribe_cards","subId":"c","after":null});
    for bad in [
        json!(null),
        json!({"known": null}),
        json!({"surprise": true}),
        json!({"known": {"epoch": "e", "cards": [{"threadId": "t"}]}}),
    ] {
        let mut v = base.clone();
        v["options"] = bad.clone();
        assert!(frame(v).is_err(), "{bad}");
    }
}

#[test]
fn options_check_bounds_known() {
    let known = |remotes: Vec<KnownRemote>, n: usize| KnownCards {
        epoch: Epoch::from("e"),
        remotes,
        cards: (0..n)
            .map(|i| KnownCard {
                thread_id: ThreadId::from(format!("t{i}")),
                node_id: None,
                card_seq: 1,
            })
            .collect(),
    };
    let remote = |id: &str| KnownRemote {
        node_id: id.into(),
        epoch: Epoch::from("g"),
    };
    let ok = CardsOptions {
        known: Some(known(vec![remote("a"), remote("b")], KNOWN_CARDS_MAX)),
        ..Default::default()
    };
    assert_eq!(ok.check(false), Ok(()));
    assert!(ok.check(true).is_err(), "known only without a cursor");
    let unsorted = CardsOptions {
        known: Some(known(vec![remote("b"), remote("a")], 1)),
        ..Default::default()
    };
    assert!(unsorted.check(false).is_err());
    let repeated = CardsOptions {
        known: Some(known(vec![remote("a"), remote("a")], 1)),
        ..Default::default()
    };
    assert!(repeated.check(false).is_err());
    let too_many = CardsOptions {
        known: Some(known(vec![], KNOWN_CARDS_MAX + 1)),
        ..Default::default()
    };
    assert!(too_many.check(false).is_err());
}

#[test]
fn coalesce_range() {
    assert!(valid_coalesce_ms(0));
    assert!(!valid_coalesce_ms(PUSH_COALESCE_MIN_MS - 1));
    assert!(valid_coalesce_ms(PUSH_COALESCE_MIN_MS));
    assert!(valid_coalesce_ms(PUSH_COALESCE_DEFAULT_MS));
    assert!(valid_coalesce_ms(PUSH_COALESCE_MAX_MS));
    assert!(!valid_coalesce_ms(PUSH_COALESCE_MAX_MS + 1));
}

#[test]
fn host_status_push_is_omitted_when_false() {
    let mut v: Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let f: HostFrame = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(&f).unwrap().get("push"), None);
    v["push"] = json!(true);
    let f: HostFrame = serde_json::from_value(v).unwrap();
    assert_eq!(serde_json::to_value(&f).unwrap()["push"], json!(true));
}

/// The launch-fold opt-in (`foldLaunched`, `open`, `set_cards_open`, `launch_fold`) and the
/// `bot_proposal_changed` push were retired: no client used them (devlog
/// 2026-12-09-unwired-frames-ratchet-lock). A frame or option naming them is refused like any unknown one.
#[test]
fn retired_launch_fold_and_proposal_push_are_refused() {
    let base = json!({"type":"subscribe_cards","subId":"c","after":null});
    for retired in [
        json!({"foldLaunched": true}),
        json!({"open": [{"threadId": "t"}]}),
    ] {
        let mut v = base.clone();
        v["options"] = retired.clone();
        assert!(frame(v).is_err(), "{retired}");
    }
    assert!(frame(json!({"type":"set_cards_open","subId":"c","open":[{"threadId":"t"}]})).is_err());
    for retired in [
        json!({"type":"launch_fold","subId":"c","launcher":{"threadId":"l"}}),
        json!({"type":"bot_proposal_changed","subId":"c","proposal":{
            "proposalId":"p","name":"Helper","face":{"shape":"squircle","color":"zinc","goat":false},
            "purpose":"Help","reason":"Because","expiresAt":"2026-12-16T00:00:00.000Z","status":"pending"}}),
    ] {
        assert!(
            serde_json::from_value::<HostFrame>(retired.clone()).is_err(),
            "{retired}"
        );
    }
}
