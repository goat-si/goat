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

#[test]
fn routine_modes_round_trip_and_preserve_future_values() {
    use goat2_contracts::ScheduledTaskRoutineMode;
    assert_eq!(
        serde_json::from_str::<ScheduledTaskRoutineMode>("\"check_in\"").unwrap(),
        ScheduledTaskRoutineMode::CheckIn
    );
    assert_eq!(
        serde_json::from_str::<ScheduledTaskRoutineMode>("\"work\"").unwrap(),
        ScheduledTaskRoutineMode::Work
    );
    let future: ScheduledTaskRoutineMode = serde_json::from_str("\"future\"").unwrap();
    assert_eq!(serde_json::to_string(&future).unwrap(), "\"future\"");
}
