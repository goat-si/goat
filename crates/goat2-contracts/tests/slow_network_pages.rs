//! `read_page.maxBytes` and the `epoch` of `page` and `history_backfill` are optional both ways: a peer that
//! never heard of them sends and reads the same bytes as before.

use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::{Value, json};

fn client(value: Value) -> Result<ClientFrame, serde_json::Error> {
    serde_json::from_value(value)
}

fn host(value: Value) -> Result<HostFrame, serde_json::Error> {
    serde_json::from_value(value)
}

#[test]
fn read_page_max_bytes_is_optional_and_never_null() {
    let old = json!({"type": "read_page", "reqId": "p", "threadId": "t", "before": 9, "limit": 30});
    let frame = client(old.clone()).unwrap();
    assert!(matches!(
        frame,
        ClientFrame::ReadPage {
            max_bytes: None,
            ..
        }
    ));
    assert_eq!(serde_json::to_value(&frame).unwrap(), old);

    let mut new = old.clone();
    new["maxBytes"] = json!(65_536);
    let frame = client(new.clone()).unwrap();
    assert!(matches!(
        frame,
        ClientFrame::ReadPage {
            max_bytes: Some(65_536),
            ..
        }
    ));
    assert_eq!(serde_json::to_value(&frame).unwrap(), new);

    for bad in [json!(null), json!(-1), json!("64k")] {
        let mut frame = old.clone();
        frame["maxBytes"] = bad.clone();
        assert!(client(frame).is_err(), "{bad}");
    }
    // A field a host does not know is skipped, which is what lets an older host answer a newer client.
    let mut unknown = old;
    unknown["fromTheFuture"] = json!(1);
    assert!(client(unknown).is_ok());
}

#[test]
fn page_and_backfill_epochs_are_optional_and_never_null() {
    for old in [
        json!({"type": "page", "reqId": "p", "threadId": "t", "lines": [], "hasMore": false}),
        json!({"type": "history_backfill", "reqId": "p", "threadId": "t", "lines": [], "hasMore": false}),
    ] {
        let epoch = |frame: &HostFrame| match frame {
            HostFrame::Page { epoch, .. } | HostFrame::HistoryBackfill { epoch, .. } => {
                epoch.as_ref().map(|e| e.as_str().to_owned())
            }
            other => panic!("unexpected {other:?}"),
        };
        let frame = host(old.clone()).unwrap();
        assert_eq!(epoch(&frame), None);
        assert_eq!(serde_json::to_value(&frame).unwrap(), old);

        let mut new = old.clone();
        new["epoch"] = json!("e1");
        let frame = host(new.clone()).unwrap();
        assert_eq!(epoch(&frame).as_deref(), Some("e1"));
        assert_eq!(serde_json::to_value(&frame).unwrap(), new);

        let mut null = old;
        null["epoch"] = json!(null);
        assert!(host(null).is_err());
    }
}
