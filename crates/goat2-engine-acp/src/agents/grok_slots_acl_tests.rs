//! R-FP-5: owner-only slot homes and records (tests of [super], beside it to keep it small).

use super::*;

/// R-FP-5: slot homes and their sign-in record are this user's alone on every platform
/// (the DACL on Windows, where a mode secures nothing).
#[test]
fn slot_homes_and_records_are_private() {
    use goat2_engine_api::private_fs::is_private;
    let root = tempfile::tempdir().unwrap();
    let store = GrokSlotStore::under_data_dir(&root.path().join("goat2-data"));
    for slot in [GrokAuthSlot::Unified, GrokAuthSlot::LegacySub] {
        store
            .save_slot_record(slot, "inst-1", Some("label".into()), None)
            .unwrap();
        assert!(is_private(store.auth_root()).unwrap());
        assert!(is_private(&store.slot_home(slot, "inst-1")).unwrap());
        assert!(is_private(&store.slot_record_path(slot, "inst-1")).unwrap());
    }
}

/// R-FP-5: a link planted in a slot home (where someone else could write before owner-only
/// ACLs) fails the launch, so Grok is never pointed through it.
#[cfg(windows)]
#[test]
fn a_link_in_a_slot_home_fails_closed_on_windows() {
    let root = tempfile::tempdir().unwrap();
    let store = GrokSlotStore::under_data_dir(&root.path().join("goat2-data"));
    let home = store
        .ensure_slot_home(GrokAuthSlot::Unified, "inst-1")
        .unwrap();
    let outside = root.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    let out = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(home.join("planted"))
        .arg(&outside)
        .output()
        .unwrap();
    assert!(out.status.success(), "mklink /J failed");
    assert!(
        store
            .ensure_slot_home(GrokAuthSlot::Unified, "inst-1")
            .is_err()
    );
}

/// R-FP-5 migration: Grok's auth.json in a slot home from before owner-only ACLs on Windows
/// (inheriting an entry letting Everyone read) is made this user's alone on the next launch.
#[cfg(windows)]
#[test]
fn an_older_readable_slot_auth_file_is_made_private() {
    use goat2_engine_api::private_fs::is_private;
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("goat2-data");
    std::fs::create_dir(&data).unwrap();
    let out = std::process::Command::new("icacls")
        .arg(&data)
        .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let store = GrokSlotStore::under_data_dir(&data);
    let home = store.slot_home(GrokAuthSlot::Unified, "inst-1");
    std::fs::create_dir_all(&home).unwrap();
    let auth = store.slot_auth_path(GrokAuthSlot::Unified, "inst-1");
    std::fs::write(&auth, r#"{"access_token":"t"}"#).unwrap();
    assert!(!is_private(&auth).unwrap());
    store
        .ensure_slot_home(GrokAuthSlot::Unified, "inst-1")
        .unwrap();
    assert!(is_private(&home).unwrap());
    assert!(is_private(&auth).unwrap());
}
