//! P3-C slice 6: a screen_cell item with a value newer than this build is refused on append
//! (3h-1), naming the field; a known one is appended.
mod common;
use common::*;
use goat2_thread_store::StoreError;
use serde_json::{Value, json};

fn cell(cell_status: &str, action: &str, engine: &str, mime: &str) -> Value {
    json!({"type": "screen_cell", "cellStatus": cell_status, "action": action, "engine": engine,
        "durationMs": 5, "images": [{"attachmentId": "a.png", "mimeType": mime, "width": 1, "height": 1, "byteLen": 1}]})
}

#[test]
fn screen_cell_future_values_are_refused_on_append_with_field_name() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let thread = tid("t");
    store
        .create_thread(Some(thread.clone()), created("b", "/w"))
        .unwrap();
    store
        .append(&thread, vec![input("i", "q"), started("r", &["i"])])
        .unwrap();
    store
        .append(
            &thread,
            vec![item(
                "r",
                "ok",
                cell("completed", "input", "builtin", "image/png"),
            )],
        )
        .unwrap();
    for (n, (body, field)) in [
        (
            cell("future", "input", "builtin", "image/png"),
            "item.cellStatus",
        ),
        (
            cell("completed", "future", "builtin", "image/png"),
            "item.action",
        ),
        (
            cell("completed", "input", "future", "image/png"),
            "item.engine",
        ),
        (
            cell("completed", "input", "builtin", "image/avif"),
            "item.images.mimeType",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let err = store
            .append(&thread, vec![item("r", &format!("bad{n}"), body)])
            .unwrap_err();
        assert!(
            matches!(err, StoreError::InvalidEvent(ref s) if s.contains(field)),
            "{field}: {err:?}"
        );
    }
}

/// A screen_cell nested in a runless request is checked like one in item.completed, and a batch
/// with a valid event before an invalid cell is refused whole (slice 6 review P3s).
#[test]
fn nested_and_batched_screen_cell_violations_are_refused_whole() {
    use goat2_thread_store::contract::*;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let thread = tid("t");
    store
        .create_thread(Some(thread.clone()), created("b", "/w"))
        .unwrap();
    store
        .append(&thread, vec![input("i", "q"), started("r", &["i"])])
        .unwrap();
    let before = std::fs::read(log_path(dir.path(), "t")).unwrap();
    let LogEvent::ItemCompleted(done) =
        item("r", "c", cell("future", "input", "builtin", "image/png"))
    else {
        unreachable!()
    };
    let mut nested = request("q", None, RequestKind::Question);
    if let LogEvent::RequestOpened(opened) = &mut nested {
        opened.item = Some(Box::new(done.item.clone()));
    }
    let err = store.append(&thread, vec![nested]).unwrap_err();
    assert!(
        matches!(err, StoreError::InvalidEvent(ref s) if s.contains("item.cellStatus")),
        "{err:?}"
    );
    let valid = item(
        "r",
        "ok",
        cell("completed", "input", "builtin", "image/png"),
    );
    let invalid = item(
        "r",
        "bad",
        cell("completed", "future", "builtin", "image/png"),
    );
    let err = store.append(&thread, vec![valid, invalid]).unwrap_err();
    assert!(
        matches!(err, StoreError::InvalidEvent(ref s) if s.contains("item.action")),
        "{err:?}"
    );
    assert_eq!(std::fs::read(log_path(dir.path(), "t")).unwrap(), before);
}

/// Built in Rust, past the read-side checks: a title, a fifth image or a bad attachment id is
/// refused on append and the log does not change (review P1s on 9c46034).
#[test]
fn directly_built_screen_cell_violations_are_refused_and_never_logged() {
    use goat2_thread_store::contract::*;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let thread = tid("t");
    store
        .create_thread(Some(thread.clone()), created("b", "/w"))
        .unwrap();
    store
        .append(&thread, vec![input("i", "q"), started("r", &["i"])])
        .unwrap();
    let valid = item("r", "c", cell("completed", "input", "builtin", "image/png"));
    let before = std::fs::read(log_path(dir.path(), "t")).unwrap();
    let mutate = |f: &dyn Fn(&mut TurnItem)| {
        let mut event = valid.clone();
        let LogEvent::ItemCompleted(done) = &mut event else {
            unreachable!()
        };
        f(&mut done.item);
        event
    };
    let cases: Vec<(LogEvent, &str)> = vec![
        (
            mutate(&|i| i.title = Some("Inbox - private@example.com".into())),
            "item.title",
        ),
        (
            mutate(&|i| {
                if let TurnItemBody::ScreenCell { images, .. } = &mut i.body {
                    let one = images[0].clone();
                    images.extend(std::iter::repeat_n(one, 4));
                }
            }),
            "item.images",
        ),
        (
            mutate(&|i| {
                if let TurnItemBody::ScreenCell { images, .. } = &mut i.body {
                    images[0].attachment_id = "../secret/path".into();
                }
            }),
            "item.images.attachmentId",
        ),
    ];
    for (event, field) in cases {
        let err = store.append(&thread, vec![event]).unwrap_err();
        assert!(
            matches!(err, StoreError::InvalidEvent(ref s) if s.contains(field)),
            "{field}: {err:?}"
        );
        assert_eq!(
            std::fs::read(log_path(dir.path(), "t")).unwrap(),
            before,
            "{field}"
        );
    }
}

/// P3-11: the engine choice on a cell row is checked on append: known engines, at most eight
/// attempts, and reasons that are short and never URL-shaped (the row stores no page address).
#[test]
fn screen_cell_engine_choice_is_checked_on_append() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let thread = tid("t");
    store
        .create_thread(Some(thread.clone()), created("b", "/w"))
        .unwrap();
    store
        .append(&thread, vec![input("i", "q"), started("r", &["i"])])
        .unwrap();
    let with_choice = |choice: Value| {
        let mut body = cell("completed", "open", "aside", "image/png");
        body["engineChoice"] = choice;
        body
    };
    let attempt =
        |engine: &str, reason: &str| json!({"engine": engine, "ok": false, "reason": reason});
    let good = with_choice(
        json!({"device": "mac", "engine": "aside", "reason": "Aside is the first ready engine",
        "attempts": [{"engine": "aside", "ok": true}]}),
    );
    store.append(&thread, vec![item("r", "ok", good)]).unwrap();
    for (n, (choice, field)) in [
        (
            json!({"device": "mac", "engine": "future", "reason": "x", "attempts": []}),
            "item.engineChoice.engine",
        ),
        (
            json!({"device": "mac", "engine": "aside", "reason": "x", "attempts": [attempt("future", "x")]}),
            "item.engineChoice.attempts.engine",
        ),
        (
            json!({"device": "mac", "engine": "aside", "reason": "x", "attempts": vec![attempt("ego", "x"); 9]}),
            "item.engineChoice.attempts",
        ),
        (
            json!({"device": "mac", "engine": "aside", "reason": "opened https://bank.example/login", "attempts": []}),
            "item.engineChoice.reason",
        ),
        (
            json!({"device": "mac", "engine": "aside", "reason": "x".repeat(513), "attempts": []}),
            "item.engineChoice.reason",
        ),
        (
            json!({"device": "mac", "engine": "builtin", "reason": "x", "attempts": [attempt("aside", "failed at http://a.example")]}),
            "item.engineChoice.attempts.reason",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let err = store
            .append(&thread, vec![item("r", &format!("bad{n}"), with_choice(choice))])
            .unwrap_err();
        assert!(
            matches!(err, StoreError::InvalidEvent(ref s) if s.contains(field)),
            "{field}: {err:?}"
        );
    }
}
