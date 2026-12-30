use super::*;
fn opts(profile: ManifestProfile) -> ManifestOptions {
    ManifestOptions {
        app_name: "GOAT".into(),
        description: None,
        bot_display_name: None,
        agent_description: None,
        background_color: None,
        profile,
    }
}
#[test]
fn profiles_and_validation() {
    let recommended = build_slack_app_manifest(&opts(ManifestProfile::Recommended)).unwrap();
    let minimal = build_slack_app_manifest(&opts(ManifestProfile::Minimal)).unwrap();
    assert!(recommended.features.agent_view.is_some());
    assert!(minimal.features.agent_view.is_none());
    assert!(
        recommended
            .oauth_config
            .scopes
            .bot
            .contains(&"assistant:write".to_owned())
    );
    let mut bad = opts(ManifestProfile::Recommended);
    bad.app_name = " ".into();
    assert_eq!(
        build_slack_app_manifest(&bad).unwrap_err(),
        "appName must be 1-35 characters"
    );
    bad.app_name = "😀".repeat(18);
    assert!(build_slack_app_manifest(&bad).is_err());
    bad.app_name = "GOAT".into();
    bad.background_color = Some("red".into());
    assert!(build_slack_app_manifest(&bad).is_err());
}
