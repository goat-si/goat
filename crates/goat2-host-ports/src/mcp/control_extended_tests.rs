use super::validate_skill_set_enabled;

#[test]
fn every_registered_built_in_skill_validates_in_built_in_scope() {
    for name in [
        "code-mode",
        "phone-use",
        "artifacts",
        "browser",
        "goat-docs",
        "genui",
        "cloud-agents",
    ] {
        assert_eq!(
            validate_skill_set_enabled(name, Some("built_in")),
            Ok(()),
            "{name}"
        );
    }
    let err = validate_skill_set_enabled("nope", Some("built_in")).unwrap_err();
    assert!(
        err.contains("code-mode") && err.contains("artifacts"),
        "{err}"
    );
}
