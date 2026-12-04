use goat2_contracts::ClientFrame;
use serde_json::json;

#[test]
fn locate_thread_is_a_closed_client_frame() {
    let value =
        json!({"type":"locate_thread","reqId":"r","clientRequestId":"c","threadId":"thread-1"});
    let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
    let mut extra = value;
    extra["unexpected"] = json!(true);
    assert!(serde_json::from_value::<ClientFrame>(extra).is_err());
}
