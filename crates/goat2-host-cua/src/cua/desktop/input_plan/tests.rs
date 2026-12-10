use super::*;

fn bound() -> BoundWindow {
    BoundWindow::new(json!({"id":"target"}), 42, 7, "org.example.Editor".into())
}

#[test]
fn menu_path_validation() {
    for path in [
        json!([]),
        json!([""]),
        json!(["  "]),
        json!([12]),
        json!(vec!["x"; 17]),
    ] {
        let args = json!({"path":path}).as_object().unwrap().clone();
        let error = validate_menu_input(&args, &mut bound(), None).unwrap_err();
        assert_eq!(error.code, "invalid_argument");
        assert_eq!(
            error.next_step,
            "Name the menu path, such as ['File', 'Open…']."
        );
    }
    let args = json!({"path":["File", "Open…"]})
        .as_object()
        .unwrap()
        .clone();
    assert_eq!(
        validate_menu_input(&args, &mut bound(), None).unwrap(),
        ["File", "Open…"]
    );
}

#[test]
fn menu_goto_sheet_trigger_is_recorded_only_with_tracker() {
    let args = json!({"path":["Go", "Go to Folder…"]})
        .as_object()
        .unwrap()
        .clone();
    let mut bound = bound();
    let mut tracker = CellWindowTracker::default();
    validate_menu_input(&args, &mut bound, Some(&mut tracker)).unwrap();
    assert_eq!(
        bound
            .sheet_trigger
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .target_id,
        "target"
    );
    let other = json!({"path":["File", "Open"]})
        .as_object()
        .unwrap()
        .clone();
    validate_menu_input(&other, &mut bound, Some(&mut tracker)).unwrap();
    assert!(bound.sheet_trigger.is_none());
}
