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

#[test]
fn every_secret_fill_marks_the_cell_so_no_screenshot_attaches_implicitly() {
    use crate::screen::app_port::AppMethod;
    use crate::screen::phone_port::PhoneMethod;
    use crate::screen::tabs::TabMethod;
    for method in [
        TabMethod::FillSecret,
        TabMethod::FillLogin,
        TabMethod::FillCard,
        TabMethod::FillOneTimeCode,
    ] {
        let mut actions = CellActions::default();
        actions.note_tab(method);
        assert!(actions.secret_fill, "{method:?}");
    }
    for method in [AppMethod::FillSecret, AppMethod::FillLogin] {
        let mut actions = CellActions::default();
        actions.note_app(method);
        assert!(actions.secret_fill, "{method:?}");
    }
    for method in [PhoneMethod::PhoneFillSecret, PhoneMethod::PhoneFillLogin] {
        let mut actions = CellActions::default();
        actions.note_phone(method);
        assert!(actions.secret_fill, "{method:?}");
    }
    let mut plain = CellActions::default();
    plain.note_tab(TabMethod::Click);
    plain.note_tab(TabMethod::Screenshot);
    plain.note_phone(PhoneMethod::PhoneTap);
    assert!(!plain.secret_fill);
}
