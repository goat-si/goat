//! The offline card list after a restart.

use std::sync::Arc;

use serde_json::json;

use crate::native_client_ffi::{
    NativeClientHandle, default_native_client_config, default_root_cards_page_query,
};

fn open(path: &std::path::Path) -> Arc<NativeClientHandle> {
    let config = default_native_client_config(path.to_string_lossy().into_owned());
    NativeClientHandle::new(config).expect("handle")
}

/// Runs the app once with this many cards, and returns the thread ids and the cursor of the next launch.
fn relaunch(cards: u64) -> (Vec<String>, Option<String>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("conversations.sqlite");
    let first = open(&path);
    let epoch = first
        .attach_socket("env".into(), "sock".into(), 1)
        .expect("attach")
        .attachment_epoch;
    let cards: Vec<_> = (0..cards)
        .map(|i| json!({"id": format!("t{i:04}"), "title": "T", "projectId": "p", "status": "idle", "updatedAtMs": 1_000 + i}))
        .collect();
    let frame = json!({"type": "cards", "subId": "s", "cards": cards}).to_string();
    first
        .ingest_raw_frame("env".into(), "sock".into(), epoch, frame, 2)
        .expect("cards");
    first
        .set_card_sync_cursor("env".into(), r#"{"epoch":"e","cardSeq":9}"#.into())
        .expect("cursor");
    first.shutdown(3).expect("shutdown");
    drop(first);

    let next = open(&path);
    let query = crate::native_client_ffi::FfiRootCardsPageQuery {
        limit: 256,
        ..default_root_cards_page_query()
    };
    let page = next.query_root_cards_page(query).expect("cards");
    let ids = page.cards.into_iter().map(|c| c.thread_id).collect();
    (
        ids,
        next.get_card_sync_cursor("env".into()).expect("cursor"),
    )
}

#[test]
fn a_launch_keeps_200_cards_and_then_asks_the_host_for_its_list_again() {
    let (ids, cursor) = relaunch(201);
    assert_eq!(ids.len(), 200);
    assert!(
        !ids.contains(&"t0000".to_owned()),
        "the oldest card is gone"
    );
    assert_eq!(cursor, None, "a cursor would hide the card that is gone");
}

#[test]
fn a_launch_with_a_short_list_asks_only_for_changes() {
    let (ids, cursor) = relaunch(200);
    assert_eq!(ids.len(), 200);
    assert!(cursor.is_some());
}

#[test]
fn threads_loaded_for_an_open_sheet_are_not_saved_in_the_list() {
    let dir = tempfile::tempdir().expect("tempdir");
    let app = open(&dir.path().join("conversations.sqlite"));
    let epoch = app
        .attach_socket("env".into(), "sock".into(), 1)
        .expect("attach")
        .attachment_epoch;
    let card = |id: &str| json!({"id": id, "title": "T", "projectId": "p", "status": "idle", "updatedAtMs": 5});
    for frame in [
        json!({"type": "card_changed", "subId": "sheet:1", "card": card("one")}),
        json!({"type": "cards_changed", "subId": "sheet:1", "cards": [card("two")]}),
        json!({"type": "card_changed", "subId": "cards", "card": card("live")}),
    ] {
        app.ingest_raw_frame("env".into(), "sock".into(), epoch, frame.to_string(), 2)
            .expect("frame");
    }
    let page = app
        .query_root_cards_page(default_root_cards_page_query())
        .expect("cards");
    let ids: Vec<_> = page.cards.into_iter().map(|c| c.thread_id).collect();
    assert_eq!(ids, ["live"]);
}
