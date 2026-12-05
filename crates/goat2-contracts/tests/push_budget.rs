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
        json!({"foldLaunched": null}),
        json!({"known": null}),
        json!({"surprise": true}),
        json!({"open": [{"threadId": "t", "nodeId": null}]}),
        json!({"open": [{"threadId": "t", "nodeId": "-bad"}]}),
        json!({"known": {"epoch": "e", "cards": [{"threadId": "t"}]}}),
    ] {
        let mut v = base.clone();
        v["options"] = bad.clone();
        assert!(frame(v).is_err(), "{bad}");
    }
}

#[test]
fn options_check_bounds_known_and_open() {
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
    let open = CardsOptions {
        open: (0..=CARDS_OPEN_MAX)
            .map(|i| CardKey {
                thread_id: ThreadId::from(format!("t{i}")),
                node_id: None,
            })
            .collect(),
        ..Default::default()
    };
    assert!(open.check(false).is_err());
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
fn routine_fields_are_card_wire_names() {
    let card: Value =
        serde_json::from_str(include_str!("fixtures/host_frame/card_changed.json")).unwrap();
    let names: Vec<String> = card["card"].as_object().unwrap().keys().cloned().collect();
    for field in ROUTINE_CARD_FIELDS {
        // optional fields absent from the example are checked against the generated TypeScript
        let ts = include_str!("../../../packages/contracts-rs/src/generated/ThreadCard.ts");
        assert!(
            names.iter().any(|n| n == field)
                || ts.contains(&format!("{field}?:"))
                || ts.contains(&format!("{field}:")),
            "{field} is a ThreadCard field"
        );
    }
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

#[test]
fn launch_fold_without_summary_clears_it() {
    let f: HostFrame = serde_json::from_value(
        json!({"type":"launch_fold","subId":"c","launcher":{"threadId":"l"}}),
    )
    .unwrap();
    assert!(matches!(f, HostFrame::LaunchFold { summary: None, .. }));
}
