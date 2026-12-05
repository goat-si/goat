#[test]
fn routine_mode_schema_names_check_in_and_work() {
    let schema =
        serde_json::to_value(schemars::schema_for!(goat2_contracts::ScheduledTaskView)).unwrap();
    let text = schema.to_string();
    assert!(
        text.contains("\"enum\":[\"check_in\",\"work\"]"),
        "missing known routine modes"
    );
}
