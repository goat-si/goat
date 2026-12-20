use super::*;

fn dummy_card(env: &str, thr: &str) -> FfiShellCard {
    FfiShellCard {
        environment_id: env.into(),
        thread_id: thr.into(),
        kind: "thread".into(),
        title: "t".into(),
        subtitle: String::new(),
        project_id: "default".into(),
        status: "ready".into(),
        owned: true,
        unread_count: 0,
        sort_ts_ms: 1,
        json_blob: "{}".into(),
    }
}

#[test]
fn runtime_state_maps_enforce_hard_caps() {
    let mut st = RuntimeState::new();
    for i in 0..(MAX_KNOWN_SHELL_CARDS + 100) {
        st.insert_known_shell_card(("e".into(), format!("k-{i}")), false, false);
    }
    assert_eq!(st.known_shell_cards.len(), MAX_KNOWN_SHELL_CARDS);

    for i in 0..(MAX_DIRTY_SHELL_CARDS + 100) {
        let tid = format!("d-{i}");
        st.insert_dirty_shell_card(("e".into(), tid.clone()), dummy_card("e", &tid));
    }
    assert_eq!(st.dirty_shell_cards.len(), MAX_DIRTY_SHELL_CARDS);

    for i in 0..(MAX_KNOWN_SHELL_CARDS + 50) {
        st.advance_stream_epoch(("e".into(), format!("s-{i}")), (i + 1) as u64);
    }
    assert_eq!(st.stream_epochs_len(), MAX_KNOWN_SHELL_CARDS);

    for i in 0..(MAX_KNOWN_SHELL_CARDS + 50) {
        st.record_completed_item(&("e".into(), "t-cap".into()), &format!("ci-{i}"), 1);
    }
    assert_eq!(st.completed_items_len(), MAX_KNOWN_SHELL_CARDS);
    let rt_key = ("e".to_owned(), "t-rt".to_owned());
    st.record_completed_item(&rt_key, "item-done", 2);
    assert!(st.is_item_completed(&rt_key, "item-done", 2));
    assert!(!st.is_item_completed(&rt_key, "item-other", 2));
    st.advance_stream_epoch(rt_key.clone(), 3);
    assert!(!st.is_item_completed(&rt_key, "item-done", 3));

    let mut md = ActiveMarkdownMap::new();
    for i in 0..(MAX_ACTIVE_MARKDOWN_SLOTS + 25) {
        assert!(
            md.upsert_for_chunk_fenced(("e".into(), format!("m-{i}")), "item", 10, 1)
                .is_some()
        );
    }
    assert_eq!(md.len(), MAX_ACTIVE_MARKDOWN_SLOTS);

    // Thread-wide fencing rejects stale epochs atomically while accepting newer epochs.
    let key = ("e".to_owned(), "m-fenced".to_owned());
    assert!(
        md.upsert_for_chunk_fenced(key.clone(), "a1", 5, 1)
            .is_some()
    );
    assert!(md.fence_key(&key, 2).is_some());
    assert!(
        md.upsert_for_chunk_fenced(key.clone(), "a1", 10, 1)
            .is_none(),
        "stale epoch < fence must be rejected"
    );
    assert!(
        md.upsert_for_chunk_fenced(key.clone(), "a2", 4, 2)
            .is_some(),
        "new epoch >= fence must be accepted"
    );

    // Item-scoped finish_item rejects ONLY the finished item in the same epoch, allowing sibling items!
    assert!(md.finish_item(&key, "a2", true, 2).is_some());
    assert!(
        md.upsert_for_chunk_fenced(key.clone(), "a2", 8, 2)
            .is_none(),
        "completed item_id in same epoch must be rejected"
    );
    assert!(
        md.upsert_for_chunk_fenced(key, "a3", 4, 2).is_some(),
        "sibling item_id in same epoch must still be accepted"
    );
}
