// Example tests: place in an existing contracts test module; adjust include_str! paths
// after copying request.json and result.json into the crate's fixtures directory.
#[test]
fn review_record_fixtures_and_invalid_boundaries() {
    use goat2_contracts::*;
    use serde_json::{Value, json};
    let request: Value = serde_json::from_str(include_str!(
        "fixtures/review_findings_record_mcp_input/canonical.json"
    ))
    .unwrap();
    let result: Value = serde_json::from_str(include_str!(
        "fixtures/review_findings_record_mcp_result/canonical.json"
    ))
    .unwrap();
    let parsed: ReviewFindingsRecordMcpInput = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), request);
    let parsed_result: ReviewFindingsRecordMcpResult =
        serde_json::from_value(result.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed_result).unwrap(), result);
    let mut empty = request.clone();
    empty["entries"] = json!([]);
    assert!(serde_json::from_value::<ReviewFindingsRecordMcpInput>(empty).is_err());
    let mut many = request.clone();
    many["entries"] = json!(vec![request["entries"][0].clone(); 101]);
    assert!(serde_json::from_value::<ReviewFindingsRecordMcpInput>(many).is_err());
    let mut missing = request.clone();
    missing["entries"][0]
        .as_object_mut()
        .unwrap()
        .remove("cites");
    assert!(serde_json::from_value::<ReviewFindingsRecordMcpInput>(missing).is_err());
    let mut null_id = request.clone();
    null_id["clientRequestId"] = Value::Null;
    assert!(serde_json::from_value::<ReviewFindingsRecordMcpInput>(null_id).is_err());
    let mut bad = request.clone();
    bad["entries"][0]["summary"] = json!("😀".repeat(2001));
    assert!(serde_json::from_value::<ReviewFindingsRecordMcpInput>(bad).is_err());
    let mut for_write = parsed.clone();
    for_write.entries.clear();
    assert!(serde_json::to_value(for_write).is_err());
    let mut for_write = parsed;
    for_write.task_id = ReviewId(" ".into());
    assert!(serde_json::to_value(for_write).is_err());
    let mut secret = request;
    secret["entries"][0]["severity"] = json!("secret-should-not-echo");
    let err = serde_json::from_value::<ReviewFindingsRecordMcpInput>(secret)
        .unwrap_err()
        .to_string();
    assert!(!err.contains("secret-should-not-echo"));
    let mut wrong = result;
    wrong["findings"][0]
        .as_object_mut()
        .unwrap()
        .remove("latestOutcome");
    assert!(serde_json::from_value::<ReviewFindingsRecordMcpResult>(wrong).is_err());
}

#[test]
fn safe_integer_and_text_limits_are_enforced_both_ways() {
    use goat2_contracts::*;
    use serde_json::json;
    for raw in ["1.0", "-9007199254740991", "9007199254740991"] {
        let parsed: ReviewExitCode = serde_json::from_str(raw).unwrap();
        assert!(serde_json::to_string(&parsed).is_ok());
    }
    for raw in ["1.5", "9007199254740992", "-9007199254740992"] {
        assert!(serde_json::from_str::<ReviewExitCode>(raw).is_err());
    }
    assert!(serde_json::to_value(ReviewExitCode(9007199254740992)).is_err());
    assert!(serde_json::from_value::<ReviewFindingId>(json!("😀".repeat(256))).is_ok());
    assert!(serde_json::from_value::<ReviewFindingId>(json!("😀".repeat(257))).is_err());
    assert!(serde_json::to_value(ReviewText("😀".repeat(2001))).is_err());
    let mut v: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/review_findings_record_mcp_input/canonical.json"
    ))
    .unwrap();
    v["entries"] = json!(vec![v["entries"][0].clone(); 100]);
    assert!(serde_json::from_value::<ReviewFindingsRecordMcpInput>(v).is_ok());
    let err = serde_json::from_str::<ReviewSeverity>("\"sensitive-unknown\"")
        .unwrap_err()
        .to_string();
    assert_eq!(err, "invalid review contract");
}
