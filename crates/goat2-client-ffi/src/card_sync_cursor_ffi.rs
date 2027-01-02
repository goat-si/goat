//! UniFFI bindings for [`goat2_client_core::card_sync_cursor`] (Issue #7117).

use goat2_client_core::card_sync_cursor::{
    apply_cards_caught_up_cursor, card_cursors_semantically_equal as core_cursors_equal,
    drop_remote_from_card_cursor, sanitize_subscribe_cards_params,
};

/// Merges a `cards_caught_up` cursor (`is_delta == true` merges `remotes` sorted ascending by
/// `nodeId` capped at 256; `is_delta == false` normalizes the full cursor). Returns `None` if
/// `incoming_cursor_json` is malformed or missing a valid `epoch`/`cardSeq`.
#[uniffi::export]
pub fn card_cursor_apply_caught_up(
    held_json: Option<String>,
    incoming_cursor_json: String,
    is_delta: bool,
) -> Option<String> {
    apply_cards_caught_up_cursor(held_json.as_deref(), &incoming_cursor_json, is_delta)
}

/// Removes `remote_node_id` from `remotes` in a serialized card cursor (omitting `"remotes"` when
/// empty), returning `held_json` unchanged if absent or malformed.
#[uniffi::export]
pub fn card_cursor_remove_remote(held_json: String, remote_node_id: String) -> String {
    drop_remote_from_card_cursor(&held_json, &remote_node_id)
}

/// Key-order-independent semantic JSON equality for two optional card-sync cursors.
#[uniffi::export]
pub fn card_cursors_semantically_equal(a: Option<String>, b: Option<String>) -> bool {
    core_cursors_equal(a.as_deref(), b.as_deref())
}

/// Strips `projectPage` from `subscribe_cards` params when a cursor, inline `after`, or
/// `options.known` is present.
#[uniffi::export]
pub fn sanitize_subscribe_cards_params_json(
    topic: String,
    params_json: Option<String>,
    cursor: Option<String>,
) -> Option<String> {
    sanitize_subscribe_cards_params(&topic, params_json.as_deref(), cursor.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_sync_cursor_ffi_exports_match_core_contract() {
        let held = r#"{"epoch":"e1","cardSeq":3,"remotes":[{"nodeId":"b","cardSeq":1}]}"#;
        let delta = r#"{"epoch":"e1","cardSeq":4,"remotes":[{"nodeId":"a","cardSeq":2}]}"#;
        let merged = card_cursor_apply_caught_up(Some(held.into()), delta.into(), true)
            .expect("merged cursor");
        assert!(card_cursors_semantically_equal(
            Some(merged.clone()),
            Some(
                r#"{"cardSeq":4,"epoch":"e1","remotes":[{"cardSeq":2,"nodeId":"a"},{"cardSeq":1,"nodeId":"b"}]}"#
                    .into()
            )
        ));

        let dropped = card_cursor_remove_remote(merged, "a".into());
        assert!(card_cursors_semantically_equal(
            Some(dropped),
            Some(r#"{"epoch":"e1","cardSeq":4,"remotes":[{"nodeId":"b","cardSeq":1}]}"#.into())
        ));

        assert_eq!(
            sanitize_subscribe_cards_params_json(
                "subscribe_cards".into(),
                Some(r#"{"projectPage":{"limit":20}}"#.into()),
                Some(r#"{"epoch":"e1","cardSeq":4}"#.into()),
            ),
            None
        );
    }
}
