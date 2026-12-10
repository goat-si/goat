//! The helper write boundary for a GitLab credential: refusal order and closed result shapes.

use serde_json::json;

use super::*;

#[test]
fn the_frame_and_helper_refusals_keep_their_order() {
    assert_eq!(admit("pr.nope", &json!({})), Err(ForgeError::BadRequest));
    assert_eq!(
        admit("pr.comment", &json!({"cwd": "/x", "body": "a"})),
        Err(ForgeError::BadRequest)
    );
    assert_eq!(
        admit("pr.comment", &json!({"body": ""})),
        Err(ForgeError::Transport)
    );
    assert_eq!(
        admit("pr.comment", &json!({"body": "a", "extra": 1})),
        Err(ForgeError::Transport)
    );
    assert_eq!(
        admit("issue.create", &json!({"title": "t"})),
        Err(ForgeError::Transport)
    );
    assert_eq!(
        admit("issue.capabilities", &json!({})),
        Err(ForgeError::Unavailable)
    );
    assert_eq!(
        admit(
            "pr.set_assignees",
            &json!({"assignees": ["a"], "assigned": true})
        ),
        Err(ForgeError::Unavailable)
    );
    assert_eq!(
        admit(
            "pr.run_action",
            &json!({"action": "close", "headSha": "abc"})
        ),
        Err(ForgeError::WritePrecondition)
    );
    assert!(
        admit(
            "pr.run_action",
            &json!({"action": "merge", "headSha": "abc", "mergeMethod": "squash"})
        )
        .is_ok()
    );
    assert_eq!(
        admit(
            "pr.submit_review",
            &json!({"verdict": "comment", "body": "", "comments": [], "revision": {"headSha": "a"}})
        ),
        Err(ForgeError::WritePrecondition)
    );
    assert!(admit("pr.submit_review", &json!({"verdict": "comment", "body": "", "comments": [
        {"path": "a.rs", "position": {"kind": "context", "oldLine": 1, "newLine": 2, "side": "left"}, "body": "x"}
    ]})).is_ok());
    assert!(is_mutation("pr.comment"));
    assert!(!is_mutation("pr.capabilities"));
}

#[test]
fn results_are_closed_shapes() {
    let key = MrKey {
        host: "g.test".into(),
        repository: "a/b".into(),
        number: 7,
    };
    assert!(is_write_result("pr.comment", &json!({}), &key));
    assert!(!is_write_result("pr.comment", &json!({"x": 1}), &key));
    assert!(is_write_result(
        "pr.merge_hold",
        &json!({"reason": null}),
        &key
    ));
    assert!(!is_write_result(
        "pr.run_action",
        &json!({"summary": {"host": "g.test", "repository": "a/b", "number": 8}}),
        &key
    ));
    assert!(is_write_result(
        "pr.label_candidates",
        &json!({"candidates": [{"name": "x", "color": null, "description": null, "isApplied": false}], "truncated": false}),
        &key
    ));
}
