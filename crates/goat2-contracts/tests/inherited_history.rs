use goat2_contracts::{ClientFrame, HostFrame, InheritedHistoryCursor};
use serde_json::json;

#[test]
fn old_frames_and_opt_in_cursors_obey_wire_contract() {
    let old = json!({"type":"subscribe_thread", "subId":"s", "threadId":"t", "after":null});
    let decoded: ClientFrame = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), old);
    let mut null_opt_in = old.clone();
    null_opt_in["includeInherited"] = json!(null);
    assert!(serde_json::from_value::<ClientFrame>(null_opt_in).is_err());
    let old_page = json!({"type":"page", "reqId":"p", "threadId":"t", "lines":[], "hasMore":false});
    let decoded: HostFrame = serde_json::from_value(old_page.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), old_page);

    let cursor = json!({"v":1,"threadId":"t","epoch":"e","lineageHash":"a".repeat(64),"segment":0,"through":1});
    let parsed: InheritedHistoryCursor = serde_json::from_value(cursor.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), cursor);
    for bad in [json!(0), json!(2), json!(null)] {
        let mut invalid = cursor.clone();
        invalid["v"] = bad;
        assert!(serde_json::from_value::<InheritedHistoryCursor>(invalid).is_err());
    }
    let mut invalid = cursor;
    invalid["lineageHash"] = json!("not-a-digest");
    assert!(serde_json::from_value::<InheritedHistoryCursor>(invalid).is_err());
}
