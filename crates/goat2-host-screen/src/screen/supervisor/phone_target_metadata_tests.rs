use super::CellActions;

#[test]
fn note_phone_target_formats_safe_device_and_curated_app_without_leaking_raw_bundle() {
    let mut actions = CellActions::default();
    actions.note_phone_target(Some("GOAT Dev iPhone"), None);
    assert_eq!(actions.targets.len(), 1);
    assert_eq!(actions.targets[0].kind, "phone");
    assert_eq!(actions.targets[0].label, "GOAT Dev iPhone");
    assert_eq!(actions.targets[0].tab_id, None);

    // Curated OS app refines existing device target in place.
    actions.note_phone_target(Some("GOAT Dev iPhone"), Some("com.apple.Preferences"));
    assert_eq!(actions.targets.len(), 1);
    assert_eq!(actions.targets[0].label, "GOAT Dev iPhone · Settings");
    assert_eq!(
        actions.targets[0].bundle_id.as_deref(),
        Some("com.apple.Preferences")
    );

    // Follow-up bare-device action preserves refined app label without duplicating target.
    actions.note_phone_target(Some("GOAT Dev iPhone"), None);
    assert_eq!(actions.targets.len(), 1);
    assert_eq!(actions.targets[0].label, "GOAT Dev iPhone · Settings");

    // Opening another curated OS app updates the refined label in place.
    actions.note_phone_target(Some("GOAT Dev iPhone"), Some("com.apple.mobilesafari"));
    assert_eq!(actions.targets.len(), 1);
    assert_eq!(actions.targets[0].label, "GOAT Dev iPhone · Safari");

    // Unknown third-party bundle never leaks raw reverse-DNS string into display label.
    let mut other = CellActions::default();
    other.note_phone_target(Some("iPhone"), Some("com.example.secretinternal"));
    assert_eq!(other.targets.len(), 1);
    assert_eq!(other.targets[0].label, "iPhone");
    assert!(!other.targets[0].label.contains("secretinternal"));

    // Slash-bearing labels are rejected.
    let mut bad = CellActions::default();
    bad.note_phone_target(Some("bad/device"), None);
    assert!(bad.targets.is_empty());
}
