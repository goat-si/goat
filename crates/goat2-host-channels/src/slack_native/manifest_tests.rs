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
#[test]
fn yaml_and_link() {
    let m = build_slack_app_manifest(&opts(ManifestProfile::Recommended)).unwrap();
    let expected = "_metadata:\n  major_version: 1\n  minor_version: 1\ndisplay_information:\n  name: \"GOAT\"\nfeatures:\n  app_home:\n    home_tab_enabled: false\n    messages_tab_enabled: true\n    messages_tab_read_only_enabled: false\n  bot_user:\n    display_name: \"GOAT\"\n    always_online: true\n  agent_view:\n    agent_description: \"Runs your GOAT coding agents from Slack: ask in a DM or mention it in a thread.\"\noauth_config:\n  scopes:\n    bot:\n      - \"app_mentions:read\"\n      - \"assistant:write\"\n      - \"channels:history\"\n      - \"channels:join\"\n      - \"channels:read\"\n      - \"chat:write\"\n      - \"chat:write.customize\"\n      - \"chat:write.public\"\n      - \"files:read\"\n      - \"groups:history\"\n      - \"groups:read\"\n      - \"im:history\"\n      - \"im:read\"\n      - \"im:write\"\n      - \"mpim:history\"\n      - \"mpim:read\"\n      - \"reactions:write\"\n      - \"team:read\"\n      - \"users:read\"\n      - \"users:read.email\"\nsettings:\n  event_subscriptions:\n    bot_events:\n      - \"agent_session_stopped\"\n      - \"app_home_opened\"\n      - \"app_mention\"\n      - \"app_uninstalled\"\n      - \"assistant_thread_started\"\n      - \"message.channels\"\n      - \"message.groups\"\n      - \"message.im\"\n      - \"message.mpim\"\n      - \"tokens_revoked\"\n  interactivity:\n    is_enabled: true\n  org_deploy_enabled: false\n  socket_mode_enabled: true\n  token_rotation_enabled: false\n";
    assert_eq!(render_slack_manifest_yaml(&m), expected);
    let url = encode_slack_manifest_deep_link(&m);
    let parsed = url::Url::parse(&url).unwrap();
    let json = parsed
        .query_pairs()
        .find(|(k, _)| k == "manifest_json")
        .unwrap()
        .1;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&json).unwrap(),
        serde_json::to_value(m).unwrap()
    );
}
