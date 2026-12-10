use super::{for_version, supports_native_goals};

#[test]
fn goals_begin_at_stable_2_2_5() {
    for version in ["2.2.5", "v2.2.5+build", "2.2.6-rc.1", "2.3.0", "3.0.0"] {
        assert!(supports_native_goals(version), "{version}");
    }
    for version in [
        "2.2.5-rc.1",
        "2.2.4",
        "2.1.999",
        "1.99.99",
        "2.2",
        "not-a-version",
        "2.2.5-",
    ] {
        assert!(!supports_native_goals(version), "{version}");
    }
}

#[test]
fn the_flags_parse_into_the_contract_with_the_goal_switch() {
    let on = for_version("2.2.5").expect("capabilities parse");
    // Not advertised until goal control is implemented (GOAL_CONTROL_IMPLEMENTED).
    assert_eq!(on.turns.supports_native_goals, Some(false));
    let off = for_version("2.0.28").expect("capabilities parse");
    assert_eq!(off.turns.supports_native_goals, Some(false));
    let round = serde_json::to_value(&off).unwrap();
    assert_eq!(
        round["approvals"]["approvalsCanOriginateFromSubagents"],
        true
    );
    assert_eq!(round["sessions"]["ownsProcess"], false);
}
