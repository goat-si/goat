use super::*;
use serde_json::json;

#[test]
fn method_classification_and_metadata() {
    assert_eq!(WRITE_METHODS.len(), 28);
    assert!(!WRITE_METHODS.contains(&"pr.stack_action"));
    assert!(is_mutation_method("pr.comment"));
    assert!(!is_mutation_method("pr.capabilities"));
    assert!(!is_mutation_method("unknown"));
    assert_eq!(
        fail_closed_permissions(json!({"labels":true,"editChangeRequest":1,"other":true})),
        json!({"labels":true,"editChangeRequest":false,"maintainerEdits":false,"other":true})
    );
    assert_eq!(
        capability_metadata(
            &json!({"autoMergeEnabled":false,"autoMergeMethod":null}),
            Some(&json!({"accountId":"a"}))
        ),
        json!({"accountId":"a","autoMergeEnabled":false,"autoMergeMethod":null})
            .as_object()
            .cloned()
            .unwrap()
    );
}

#[test]
fn admission_rejects_unknown_fields_and_guard_misuse() {
    for method in WRITE_METHODS {
        assert!(
            matches!(
                parse_write_input("github", method, &json!({"unexpected":true})),
                Err(ForgeError::BadRequest)
            ),
            "{method}"
        );
    }
    assert!(parse_write_input("github", "pr.comment", &json!({"body":"hello"})).is_ok());
    assert!(matches!(
        parse_write_input("github", "pr.comment", &json!({"body":""})),
        Err(ForgeError::BadRequest)
    ));
    assert!(matches!(
        parse_write_input(
            "forgejo",
            "pr.submit_review",
            &json!({"verdict":"approve","body":"","comments":[],"revision":{"headSha":"abc"}})
        ),
        Err(ForgeError::WritePrecondition)
    ));
    assert!(matches!(
        parse_write_input(
            "github",
            "pr.run_action",
            &json!({"action":"ready","headSha":"abc"})
        ),
        Err(ForgeError::WritePrecondition)
    ));
}

#[test]
fn admission_accepts_each_method() {
    let cases = [
        ("issue.capabilities", json!({})),
        ("issue.candidates", json!({})),
        ("issue.create", json!({"title":"t","body":""})),
        ("issue.comment", json!({"body":"x"})),
        ("issue.update", json!({"body":""})),
        ("issue.state", json!({"state":"open"})),
        ("pr.capabilities", json!({})),
        ("pr.routing_identity", json!({})),
        ("pr.merge_hold", json!({})),
        ("pr.run_action", json!({"action":"ready"})),
        ("pr.update", json!({"body":""})),
        ("pr.comment", json!({"body":"x"})),
        (
            "pr.update_comment",
            json!({"commentId":"1","kind":"issue-comment","body":"x"}),
        ),
        (
            "pr.submit_review",
            json!({"verdict":"approve","body":"","comments":[]}),
        ),
        ("pr.reply_thread", json!({"threadId":"1","body":"x"})),
        (
            "pr.set_thread_resolution",
            json!({"threadId":"1","resolved":true}),
        ),
        ("pr.set_reaction", json!({"content":"heart","reacted":true})),
        ("pr.set_file_viewed", json!({"path":"f","viewed":true})),
        ("pr.reviewer_candidates", json!({})),
        (
            "pr.request_reviewers",
            json!({"reviewers":[{"id":"1","kind":"user"}],"requested":true}),
        ),
        ("pr.label_candidates", json!({})),
        ("pr.base_candidates", json!({})),
        ("pr.set_labels", json!({"labels":["x"],"applied":true})),
        ("pr.assignee_candidates", json!({})),
        (
            "pr.set_assignees",
            json!({"assignees":["x"],"assigned":true}),
        ),
        ("pr.milestone_candidates", json!({})),
        ("pr.set_milestone", json!({"milestone":null})),
        (
            "pr.watch_fingerprints",
            json!({"items":[{"repository":"a/b","number":1}]}),
        ),
    ];
    assert_eq!(cases.len(), WRITE_METHODS.len());
    for (method, input) in cases {
        assert_eq!(
            parse_write_input("github", method, &input).ok(),
            input.as_object().cloned(),
            "{method}"
        );
    }
}
