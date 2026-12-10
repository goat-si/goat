use super::supports_native_goals;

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
