//! The zero-idle first answer, group rows, group pages and group read on the wire.

use goat2_contracts::{CardsOptions, ClientFrame, HostFrame};
use serde_json::{Value, json};

fn subscription(request: Value) -> Value {
    json!({"type":"subscribe_cards","subId":"s","after":null,"includeRemote":true,"projectPage":request})
}

#[test]
fn requests_round_trip() {
    for request in [
        json!({"kind":"initial","zeroIdleChildren":true}),
        json!({"kind":"initial","zeroIdleChildren":true,"initialBudget":35}),
        json!({"kind":"group","groupKey":"thread:a","before":null}),
        json!({"kind":"group","groupKey":"thread:a","nodeId":"node-b","filter":"completed","limit":25,"before":"x"}),
    ] {
        let wire = subscription(request);
        let parsed: ClientFrame = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), wire);
    }
    let read = json!({"type":"mark_group_read","reqId":"r","clientRequestId":"k","groupKey":"thread:a",
        "untilSeq":812,"epoch":"e","machine":{"nodeId":"node-b","name":"B"}});
    let parsed: ClientFrame = serde_json::from_value(read.clone()).unwrap();
    assert_eq!(parsed.client_request_id(), Some("k"));
    assert_eq!(serde_json::to_value(parsed).unwrap(), read);
}

#[test]
fn out_of_range_requests_are_refused() {
    for request in [
        json!({"kind":"initial","zeroIdleChildren":true,"initialBudget":0}),
        json!({"kind":"initial","zeroIdleChildren":true,"initialBudget":201}),
        json!({"kind":"initial","zeroIdleChildren":true,"initialBudget":null}),
        json!({"kind":"group","groupKey":"","before":null}),
        json!({"kind":"group","groupKey":"thread:a"}),
        json!({"kind":"group","groupKey":"thread:a","before":null,"limit":101}),
        json!({"kind":"group","groupKey":"thread:a","before":null,"filter":"unread"}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(subscription(request.clone())).is_err(),
            "{request}"
        );
    }
}

#[test]
fn rows_round_trip_and_omit_what_is_absent() {
    let totals = json!({"total":3,"running":1,"needsYou":0,"failedUnread":0,"unread":2});
    for wire in [
        json!({"type":"group_rollups","subId":"s","epoch":"e","seq":9,"reset":true,"rows":[
            {"groupKey":"thread:a","kind":"thread","ownerThreadId":"a","total":3,"running":1,"needsYou":0,
             "failedUnread":0,"unread":2,"latestActivityAt":"2026-12-24T00:00:00Z","latestSeq":9}],
            "totals":totals,"groupCount":1}),
        json!({"type":"group_rollups","subId":"s","nodeId":"node-b","epoch":"e","seq":9,"rows":[],
            "totals":totals,"groupCount":1,"unreadPending":4,"omittedCount":2,"stale":true}),
        json!({"type":"card_page","subId":"s","pages":[{"projectId":null,"before":null,"totalCount":3,
            "remaining":0,"groupKey":"thread:a"}]}),
    ] {
        let parsed: HostFrame = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), wire);
    }
}

#[test]
fn an_older_peer_never_sees_the_new_card_option() {
    assert_eq!(
        serde_json::to_value(CardsOptions::default()).unwrap(),
        json!({})
    );
}
