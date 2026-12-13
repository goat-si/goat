use super::*;
use goat2_contracts::ClientPreferencesPatch;
use serde_json::json;

#[test]
fn fresh_legacy_and_roundtrip_keep_unrelated_fields() {
    let dir = tempfile::tempdir().unwrap();
    let store = AppearanceStore::open(dir.path());
    assert_eq!(
        serde_json::to_value(store.read_preferences().unwrap()).unwrap(),
        json!({})
    );
    let path = dir.path().join("settings/client.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        r#"{"version":1,"futureEnvelope":true,"settings":{"themeMode":"dark","futureSetting":42}}"#,
    )
    .unwrap();
    let store = AppearanceStore::open(dir.path());
    assert_eq!(
        serde_json::to_value(store.read_preferences().unwrap()).unwrap(),
        json!({})
    );
    let patch: ClientPreferencesPatch = serde_json::from_value(json!({"onboardingStartedAt":"2026-12-05T00:00:00Z","onboardingCompletedAt":"2026-12-05T00:00:00Z","defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}})).unwrap();
    let before = std::fs::read(&path).unwrap();
    let invalid = serde_json::from_value(json!({"onboardingStartedAt":"now"})).unwrap();
    assert!(store.update_preferences(invalid).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let saved = store.update_preferences(patch).unwrap();
    assert_eq!(
        saved.onboarding_completed_at.as_deref(),
        Some("2026-12-05T00:00:00Z")
    );
    assert_eq!(
        saved.onboarding_started_at.as_deref(),
        Some("2026-12-05T00:00:00Z")
    );
    let reopened = AppearanceStore::open(dir.path());
    assert_eq!(reopened.read_preferences().unwrap(), saved);
    let disk: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(disk["futureEnvelope"], true);
    assert_eq!(disk["settings"]["futureSetting"], 42);
    assert_eq!(disk["settings"]["themeMode"], "dark");
    let patch = serde_json::from_value(json!({"defaultModelSelection":null})).unwrap();
    assert!(
        reopened
            .update_preferences(patch)
            .unwrap()
            .default_model_selection
            .is_none()
    );
    assert!(
        AppearanceStore::open(dir.path())
            .read_preferences()
            .unwrap()
            .default_model_selection
            .is_none()
    );
}

#[test]
fn interrupted_first_write_recovers_after_restart_but_a_deleted_saved_file_stays_refused() {
    let dir = tempfile::tempdir().unwrap();
    let started: ClientPreferencesPatch =
        serde_json::from_value(serde_json::json!({"onboardingStartedAt":"2026-12-05T00:00:00Z"}))
            .unwrap();
    let first = AppearanceStore::open(dir.path());
    FAIL_NEXT_CLIENT_WRITE.with(|f| f.set(true));
    assert!(first.update_preferences(started.clone()).is_err());
    // The same process keeps working after the failed first write.
    assert!(first.read_preferences().is_ok());
    drop(first);
    // Restart: nothing was saved, so this is still a fresh install, not a deleted file.
    let restarted = AppearanceStore::open(dir.path());
    assert_eq!(restarted.read_preferences().unwrap(), Default::default());
    let saved = restarted.update_preferences(started).unwrap();
    assert_eq!(
        saved.onboarding_started_at.as_deref(),
        Some("2026-12-05T00:00:00Z")
    );
    drop(restarted);
    // A file that was saved and then deleted is still refused, before and after a restart.
    std::fs::remove_file(dir.path().join("settings/client.json")).unwrap();
    assert!(
        AppearanceStore::open(dir.path())
            .read_preferences()
            .is_err()
    );
}

#[test]
fn empty_update_creates_file_for_safe_replay() {
    let dir = tempfile::tempdir().unwrap();
    let store = AppearanceStore::open(dir.path());
    assert_eq!(
        store
            .update_preferences(ClientPreferencesPatch::default())
            .unwrap(),
        Default::default()
    );
    let path = dir.path().join("settings/client.json");
    assert!(path.is_file());
    std::fs::remove_file(path).unwrap();
    assert!(
        store
            .update_preferences(ClientPreferencesPatch::default())
            .is_err()
    );
}

#[test]
fn legacy_file_is_marked_and_missing_file_after_restart_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings/client.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{"version":1,"settings":{"themeMode":"dark"}}"#).unwrap();
    let legacy = AppearanceStore::open(dir.path());
    assert!(legacy.read_preferences().is_ok());
    assert!(dir.path().join("settings/client.initialized").exists());
    std::fs::remove_file(path).unwrap();
    assert!(legacy.read_preferences().is_err());
    assert!(
        AppearanceStore::open(dir.path())
            .read_preferences()
            .is_err()
    );
    let pristine = tempfile::tempdir().unwrap();
    assert!(
        AppearanceStore::open(pristine.path())
            .read_preferences()
            .is_ok()
    );
}

#[test]
fn corrupt_or_invalid_preferences_refuse_reads_and_writes() {
    for body in [
        "broken",
        r#"{"version":1,"settings":{"onboardingCompletedAt":7}}"#,
        r#"{"version":1,"settings":{"onboardingCompletedAt":"now"}}"#,
        r#"{"version":1,"settings":{"defaultModelSelection":{"instanceId":"codex","model":""}}}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings/client.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        let store = AppearanceStore::open(dir.path());
        assert!(store.read_preferences().is_err());
        assert!(
            store
                .update_preferences(ClientPreferencesPatch::default())
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), body);
    }
}
