use super::todo_list;
use serde_json::json;

#[test]
fn todos_preserve_native_positions_and_reject_invalid_states() {
    let data = json!({"todos":[{"content":" first ","status":"pending"},{"content":"skip","status":"cancelled"},{"content":" ","status":"in_progress"},{"content":"done","status":"completed"}]});
    let item = todo_list(
        &data,
        "session",
        "turn",
        "call",
        Some("plan"),
        "2026-01-01T00:00:01Z",
        None,
    )
    .unwrap();
    assert_eq!(item["planId"], "plan");
    assert_eq!(
        item["steps"],
        json!([{"id":"call:1","text":"first","status":"pending"},{"id":"call:3","text":"Todo 3","status":"running"},{"id":"call:4","text":"done","status":"completed"}])
    );
    assert!(
        todo_list(
            &json!({"todos":[{"content":"x","status":"other"}]}),
            "session",
            "turn",
            "call",
            Some("plan"),
            "now",
            None
        )
        .is_none()
    );
    assert!(todo_list(&data, "session", "turn", "call", None, "now", None).is_none());
}
