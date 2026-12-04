use goat2_contracts::{ParsedLine, parse_log_line};

#[test]
fn known_event_with_future_request_kind_is_read() {
    let mut line: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/log_line/request_opened.json"
    ))
    .unwrap();
    line["kind"] = "future_kind".into();
    let parsed = parse_log_line(&line.to_string()).expect("future enum must not corrupt a line");
    let ParsedLine::Known(parsed) = parsed else {
        panic!("known event must remain readable");
    };
    assert_eq!(serde_json::to_value(parsed).unwrap(), line);
}
