use crate::contracts::CoreContractError;

use super::{
    AgentVisibilityScope, ClientPreferences, MAX_PREFERENCES_JSON_BYTES, NotificationPrivacyMode,
    PreferencesError, PreferencesPatch, PreferencesStore, ThemePreference,
};

#[test]
fn defaults_enforce_owned_agents_only_and_safe_generic_privacy() {
    let store = PreferencesStore::new();
    let prefs = store.snapshot();
    assert_eq!(prefs, ClientPreferences::default());
    assert_eq!(prefs.theme, ThemePreference::System);
    assert_eq!(
        prefs.agent_visibility,
        AgentVisibilityScope::OwnedAgentsOnly
    );
    assert_eq!(
        prefs.notification_privacy,
        NotificationPrivacyMode::SafeGeneric
    );
    assert!(!prefs.compact_density);
    assert!(prefs.haptics_enabled);
    assert_eq!(prefs.active_machine_id, None);
    assert!(prefs.live_activities_enabled);
    assert!(prefs.sync_host_theme);
    assert_eq!(prefs.locale, "system");
    assert_eq!(store.revision(), 0);
}

#[test]
fn json_patch_merges_valid_fields_and_round_trips_deterministically() {
    let mut store = PreferencesStore::new();
    let updated = store
        .apply_patch_json(
            r#"{
                "theme": "dark",
                "agentVisibility": "all_workspace_agents",
                "notificationPrivacy": "full_preview",
                "compactDensity": true,
                "hapticsEnabled": false,
                "activeMachineId": "env_mac_studio_01",
                "locale": "en-US"
            }"#,
        )
        .expect("apply valid patch");

    assert_eq!(store.revision(), 1);
    assert_eq!(updated.theme, ThemePreference::Dark);
    assert_eq!(
        updated.agent_visibility,
        AgentVisibilityScope::AllWorkspaceAgents
    );
    assert_eq!(
        updated.notification_privacy,
        NotificationPrivacyMode::FullPreview
    );
    assert!(updated.compact_density);
    assert!(!updated.haptics_enabled);
    assert_eq!(
        updated.active_machine_id.as_deref(),
        Some("env_mac_studio_01")
    );
    assert_eq!(updated.locale, "en-US");

    // Re-applying identical patch does not bump revision.
    store
        .apply_patch_json(r#"{"theme": "dark"}"#)
        .expect("idempotent patch");
    assert_eq!(store.revision(), 1);

    // Explicit null clears activeMachineId.
    let cleared = store
        .apply_patch_json(r#"{"activeMachineId": null}"#)
        .expect("clear active machine");
    assert_eq!(cleared.active_machine_id, None);
    assert_eq!(store.revision(), 2);

    // Round-trip deterministic JSON serialization.
    let json_a = store.to_json().expect("serialize a");
    let rehydrated = PreferencesStore::from_json(&json_a).expect("rehydrate");
    let json_b = rehydrated.to_json().expect("serialize b");
    assert_eq!(json_a, json_b);
    assert_eq!(rehydrated.snapshot(), store.snapshot());

    // Reset back to privacy defaults.
    let reset = store.reset_defaults();
    assert_eq!(
        reset.agent_visibility,
        AgentVisibilityScope::OwnedAgentsOnly
    );
    assert_eq!(
        reset.notification_privacy,
        NotificationPrivacyMode::SafeGeneric
    );
    assert_eq!(store.revision(), 3);
}

#[test]
fn invalid_patch_is_transactional_and_rejects_unknown_keys_or_bad_values() {
    let mut store = PreferencesStore::new();
    store
        .apply_patch(PreferencesPatch {
            theme: Some(ThemePreference::Light),
            active_machine_id: Some(Some("node-alpha".into())),
            ..PreferencesPatch::default()
        })
        .expect("seed");
    let before = store.snapshot();
    let rev_before = store.revision();

    // Unknown key in same patch as valid key must reject whole patch atomically without echoing
    // untrusted key text.
    let err = store
        .apply_patch_json(r#"{"theme": "dark", "Bearer SECRET_KEY_NAME": true}"#)
        .expect_err("unknown key");
    assert!(matches!(
        err,
        PreferencesError::InvalidPreference { ref key, .. } if key == "unknown"
    ));
    assert!(!err.to_string().contains("SECRET_KEY_NAME"));
    assert_eq!(store.snapshot(), before);
    assert_eq!(store.revision(), rev_before);

    // P2-5: duplicate JSON keys and conflicting camelCase/snake_case aliases must be rejected.
    assert!(matches!(
        store.apply_patch_json(
            r#"{"notificationPrivacy":42,"notificationPrivacy":"full_preview"}"#
        ),
        Err(PreferencesError::InvalidPreference { ref key, .. }) if key == "notificationPrivacy"
    ));
    assert!(matches!(
        store.apply_patch_json(
            r#"{"notificationPrivacy":"safe_generic","notification_privacy":"full_preview"}"#
        ),
        Err(PreferencesError::InvalidPreference { ref key, .. }) if key == "notificationPrivacy"
    ));
    assert_eq!(
        store.snapshot().notification_privacy,
        NotificationPrivacyMode::SafeGeneric
    );

    // Invalid enum value.
    assert!(matches!(
        store.apply_patch_json(r#"{"notificationPrivacy": "leak_everything"}"#),
        Err(PreferencesError::InvalidPreference { ref key, .. }) if key == "notificationPrivacy"
    ));

    // Type mismatch.
    assert!(matches!(
        store.apply_patch_json(r#"{"compactDensity": "yes"}"#),
        Err(PreferencesError::InvalidPreference { ref key, .. }) if key == "compactDensity"
    ));

    // Non-object root.
    assert!(matches!(
        store.apply_patch_json(r#"["dark"]"#),
        Err(PreferencesError::InvalidPreference { ref key, .. }) if key == "$"
    ));

    // Control characters / empty activeMachineId.
    assert!(matches!(
        store.apply_patch_json(r#"{"activeMachineId": "   "}"#),
        Err(PreferencesError::InvalidPreference { ref key, .. }) if key == "activeMachineId"
    ));
    assert!(matches!(
        store.apply_patch_json(r#"{"activeMachineId": "node\n1"}"#),
        Err(PreferencesError::InvalidPreference { ref key, .. }) if key == "activeMachineId"
    ));

    // Oversized JSON.
    let huge = format!(
        r#"{{"locale":"{}"}}"#,
        "a".repeat(MAX_PREFERENCES_JSON_BYTES)
    );
    assert!(matches!(
        store.apply_patch_json(&huge),
        Err(PreferencesError::Contract(
            CoreContractError::CapacityExceeded { .. }
        ))
    ));

    // Store stayed untouched after every failure.
    assert_eq!(store.snapshot(), before);
    assert_eq!(store.revision(), rev_before);
}
