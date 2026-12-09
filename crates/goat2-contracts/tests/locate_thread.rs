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

#[test]
fn location_values_round_trip_and_reject_null_and_oversize_lists() {
    use goat2_contracts::CommandValue;
    for location in [
        json!({"threadId":"t","outcome":"local"}),
        json!({"threadId":"t","outcome":"remote","machine":{"nodeId":"b","name":"B"}}),
        json!({"threadId":"t","outcome":"not_found","unreachable":[{"nodeId":"b","name":"B"}]}),
        json!({"threadId":"t","outcome":"not_found","unreachable":[{"nodeId":"b","name":"B"}],"unreachableOmitted":83}),
        json!({"threadId":"t","outcome":"ambiguous","owners":[{"nodeId":"a","name":"A"},{"nodeId":"b","name":"B"}]}),
        json!({"threadId":"t","outcome":"future"}),
    ] {
        let value = json!({"threadLocation":location});
        let decoded: CommandValue = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), value);
    }
    assert!(serde_json::from_value::<CommandValue>(json!({"threadLocation":null})).is_err());
    for bad in [json!(null), json!(0)] {
        assert!(
            serde_json::from_value::<CommandValue>(
                json!({"threadLocation":{"threadId":"t","outcome":"not_found","unreachableOmitted":bad}})
            )
            .is_err()
        );
    }
    for field in ["owners", "unreachable"] {
        let mut location = json!({"threadId":"t","outcome":"ambiguous"});
        location[field] = json!(null);
        assert!(
            serde_json::from_value::<CommandValue>(json!({"threadLocation":location})).is_err()
        );
        location[field] = json!(vec![json!({"nodeId":"b","name":"B"}); 17]);
        assert!(
            serde_json::from_value::<CommandValue>(json!({"threadLocation":location})).is_err()
        );
    }
}
