use super::*;

#[test]
fn filters_non_windows_and_other_processes() {
    let value = json!({"windows": [
        {"window_id": 7, "pid": 42, "title": "Document"},
        {"window_id": 8, "pid": 43},
        {"window_id": 9, "layer": 1},
        {"window_id": 10, "is_on_screen": false},
        {"window_id": 11, "bounds": {"width": 1, "height": 20}}
    ]});
    assert_eq!(
        windows_of(&value, 42)
            .iter()
            .map(|w| w.window_id)
            .collect::<Vec<_>>(),
        vec![7]
    );
}
