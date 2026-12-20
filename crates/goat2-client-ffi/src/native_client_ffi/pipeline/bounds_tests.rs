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

    for i in 0..(MAX_BUFFERED_VISIBLE_META + 50) {
        st.upsert_buffered_visible_meta(
            ("e".into(), format!("b-{i}")),
            "item".into(),
            0,
            None,
            0,
            false,
        );
    }
    assert_eq!(st.buffered_visible_meta.len(), MAX_BUFFERED_VISIBLE_META);

    let mut md = ActiveMarkdownMap::new();
    for i in 0..(MAX_ACTIVE_MARKDOWN_SLOTS + 25) {
        assert!(
            md.upsert_for_chunk_fenced(("e".into(), format!("m-{i}")), "item", 10, 1)
                .is_some()
        );
    }
    assert_eq!(md.len(), MAX_ACTIVE_MARKDOWN_SLOTS);

    // Fencing rejects stale epochs atomically while accepting newer epochs.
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
        md.upsert_for_chunk_fenced(key, "a2", 4, 2).is_some(),
        "new epoch >= fence must be accepted"
    );
}
