//! P3-C slice 12: `dynamic_tool.outputMeta` on append. A status newer than this build is refused
//! naming the field (3h-1); a known one is kept as written while the output is omitted.
mod common;
use common::*;
use goat2_thread_store::StoreError;
use serde_json::{Value, json};

fn tool(meta: Value) -> Value {
    json!({"type": "dynamic_tool", "toolName": "t", "input": {}, "output": {"big": "y".repeat(10_000)},
        "outputMeta": meta})
}

#[test]
fn output_meta_is_kept_while_output_is_omitted_and_future_statuses_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let thread = tid("t");
    let meta = json!({"htmlRender": {"attachmentId": "att-1", "title": "R", "height": 480},
        "threads": [{"threadId": "c", "status": "rolled_back"}], "futureKey": [1]});
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(thread.clone()), created("b", "/w"))
            .unwrap();
        store
            .append(&thread, vec![input("i", "q"), started("r", &["i"])])
            .unwrap();
        store
            .append(&thread, vec![item("r", "ok", tool(meta.clone()))])
            .unwrap();
        let before = std::fs::read(log_path(dir.path(), "t")).unwrap();
        for (n, (bad, field)) in [
            (json!({"status": "future"}), "item.outputMeta.status"),
            (
                json!({"threads": [{"status": "future"}]}),
                "item.outputMeta.threads.status",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let err = store
                .append(&thread, vec![item("r", &format!("bad{n}"), tool(bad))])
                .unwrap_err();
            assert!(
                matches!(err, StoreError::InvalidEvent(ref s) if s.contains(field)),
                "{field}: {err:?}"
            );
        }
        assert_eq!(std::fs::read(log_path(dir.path(), "t")).unwrap(), before);
    }
    // After a restart the line still carries the metadata as sent and no output.
    let (store, _) = open(dir.path());
    let lines = store.read_raw(&thread, 0, 100).unwrap();
    let line: Value = lines
        .iter()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|l| l["item"]["id"] == "ok")
        .unwrap();
    assert_eq!(line["item"]["outputMeta"], meta);
    assert_eq!(line["item"]["outputOmitted"], true);
    assert!(line["item"].get("output").is_none());
}

/// Slice 14: an `extra` key naming an unset typed field (here an unchecked `status`) is refused
/// on append, so the known-status check cannot be bypassed.
#[test]
fn a_typed_name_in_extra_is_refused_on_append() {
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
    let mut event = item("r", "x", tool(json!({"threadId": "a"})));
    let LogEvent::ItemCompleted(done) = &mut event else {
        panic!()
    };
    let TurnItemBody::DynamicTool {
        output_meta: Some(meta),
        ..
    } = &mut done.item.body
    else {
        panic!()
    };
    meta.extra.insert("status".into(), json!("future"));
    let before = std::fs::read(log_path(dir.path(), "t")).unwrap();
    let err = store.append(&thread, vec![event]).unwrap_err();
    assert!(
        matches!(err, StoreError::InvalidEvent(ref s) if s.contains("item.outputMeta")),
        "{err:?}"
    );
    assert_eq!(std::fs::read(log_path(dir.path(), "t")).unwrap(), before);
}
