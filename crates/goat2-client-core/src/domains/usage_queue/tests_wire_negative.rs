//! Negative & contract-boundary regression tests for `usage_queue` wire builders (C-Gate R1 P1/P2).

use goat2_contracts::ClientFrame;
use serde_json::json;

use super::*;

#[test]
fn cgate_p1_browse_directory_enforces_512_utf16_limit() {
    let ok_path = "a".repeat(512);
    let built = build_client_frame(
        "browse_directory",
        &json!({
            "reqId": "r1",
            "clientRequestId": "c1",
            "partialPath": ok_path
        })
        .to_string(),
    )
    .expect("512 units ok");
    assert!(serde_json::from_str::<ClientFrame>(&built.frame_json).is_ok());

    let too_long = "a".repeat(513);
    assert!(
        build_client_frame(
            "browse_directory",
            &json!({
                "reqId": "r1",
                "clientRequestId": "c1",
                "partialPath": too_long
            })
            .to_string()
        )
        .is_err()
    );
}

#[test]
fn cgate_p1_pull_request_ref_matches_valid_pr_ref_both_directions() {
    // Reject scheme/user in host and invalid repository segments.
    for bad in [
        json!({ "host": "https://github.com", "repository": "owner/repo", "number": 1 }),
        json!({ "host": "user@github.com", "repository": "owner/repo", "number": 1 }),
        json!({ "host": "github.com", "repository": "noslash", "number": 1 }),
        json!({ "host": "github.com", "repository": "owner/..", "number": 1 }),
        json!({ "host": "github.com", "repository": "owner//repo", "number": 1 }),
        json!({ "host": "github.com", "repository": "owner/ repo", "number": 1 }),
        json!({ "host": "github.com", "repository": "owner/repo", "number": 0 }),
    ] {
        assert!(
            build_client_frame(
                "subscribe_pull_request",
                &json!({
                    "subId": "s1",
                    "cwd": "/work/repo",
                    "pullRequest": bad
                })
                .to_string()
            )
            .is_err(),
            "should reject invalid pullRequest: {bad}"
        );
    }

    // Accept >256-byte enterprise host (<=512) and deep subgroup repo (<=2048) + full u32::MAX PR number.
    let long_host = format!("{}.example.com", "a".repeat(300));
    let deep_repo = format!("org/{}repo", "sub/".repeat(80));
    let built = build_client_frame(
        "subscribe_pull_request",
        &json!({
            "subId": "s1",
            "cwd": "/work/repo",
            "pullRequest": { "host": long_host, "repository": deep_repo, "number": u32::MAX }
        })
        .to_string(),
    )
    .expect("long enterprise host/repo valid");
    assert!(matches!(
        serde_json::from_str::<ClientFrame>(&built.frame_json).expect("valid ClientFrame"),
        ClientFrame::SubscribePullRequest { .. }
    ));
}

#[test]
fn cgate_p1_change_thread_workspace_validates_https_repo_url_and_github_slug() {
    for bad_strategy in [
        json!({ "type": "worktree", "repoUrl": "http://localhost/a/b" }),
        json!({ "type": "worktree", "repoUrl": "https://127.0.0.1/a/b" }),
        json!({ "type": "worktree", "repoUrl": "ssh://git@github.com/a/b" }),
        json!({ "type": "worktree", "githubRepo": "not-a-slug" }),
        json!({ "type": "worktree", "githubRepo": "a/b/c" }),
        json!({ "type": "worktree", "githubRepo": format!("owner/{}", "r".repeat(205)) }),
        json!({ "type": "worktree", "repoUrl": "https://github.com/a/b", "githubRepo": "a/b" }),
    ] {
        assert!(
            build_client_frame(
                "change_thread_workspace",
                &json!({
                    "reqId": "r1",
                    "clientRequestId": "c1",
                    "threadId": "thr-1",
                    "workspaceStrategy": bad_strategy
                })
                .to_string()
            )
            .is_err(),
            "should reject invalid workspaceStrategy: {bad_strategy}"
        );
    }

    // Valid https repoUrl & valid githubRepo pass core AND real ClientFrame.
    let ok_url = build_client_frame(
        "change_thread_workspace",
        &json!({
            "reqId": "r1",
            "clientRequestId": "c1",
            "threadId": "thr-1",
            "workspaceStrategy": { "type": "worktree", "repoUrl": "https://github.com/goat-si/goat" }
        })
        .to_string(),
    )
    .expect("valid https repoUrl");
    assert!(serde_json::from_str::<ClientFrame>(&ok_url.frame_json).is_ok());

    let ok_slug = build_client_frame(
        "change_thread_workspace",
        &json!({
            "reqId": "r2",
            "clientRequestId": "c2",
            "threadId": "thr-1",
            "workspaceStrategy": { "type": "worktree", "githubRepo": "goat-si/goat" }
        })
        .to_string(),
    )
    .expect("valid githubRepo");
    assert!(serde_json::from_str::<ClientFrame>(&ok_slug.frame_json).is_ok());
}

#[test]
fn cgate_p1_pr_diff_file_contents_rejects_untrimmed_or_blank_paths() {
    for (old_p, new_p) in [
        (" ", "src/a.rs"),
        (" src/a.rs ", "src/a.rs"),
        ("src/a.rs", "src/b.rs "),
    ] {
        assert!(
            build_client_frame(
                "pull_request_diff_file_contents",
                &json!({
                    "reqId": "r1",
                    "clientRequestId": "c1",
                    "cwd": "/work/repo",
                    "pullRequest": { "host": "github.com", "repository": "goat-si/goat", "number": 1 },
                    "changeType": "change",
                    "oldPath": old_p,
                    "newPath": new_p
                })
                .to_string()
            )
            .is_err()
        );
    }
}

#[test]
fn cgate_p1_machine_name_trims_ecmascript_whitespace_and_rejects_bom_only() {
    assert!(
        build_client_frame(
            "set_machine_interest",
            &json!({
                "reqId": "r1",
                "clientRequestId": "c1",
                "machine": { "nodeId": "mac-1", "name": "\u{feff}" },
                "level": "focus"
            })
            .to_string()
        )
        .is_err()
    );
}

#[test]
fn cgate_p2_present_nonnull_rejects_explicit_null_and_allows_u32_max() {
    // Explicit null on optional non-nullable field rejected.
    assert!(
        build_client_frame(
            "merge_back",
            &json!({
                "reqId": "r1",
                "clientRequestId": "c1",
                "threadId": "thr-1",
                "targetThreadId": "thr-0",
                "runId": null
            })
            .to_string()
        )
        .is_err()
    );

    // Full u32::MAX allowed on revert_checkpoint.turn and memory_search.limit.
    let revert = build_client_frame(
        "revert_checkpoint",
        &json!({
            "reqId": "r1",
            "clientRequestId": "c1",
            "threadId": "thr-1",
            "turn": u32::MAX,
            "restoreFiles": false
        })
        .to_string(),
    )
    .expect("u32::MAX turn");
    assert!(serde_json::from_str::<ClientFrame>(&revert.frame_json).is_ok());

    let mem = build_client_frame(
        "memory_search",
        &json!({
            "reqId": "r2",
            "clientRequestId": "c2",
            "query": "test",
            "limit": u32::MAX
        })
        .to_string(),
    )
    .expect("u32::MAX limit");
    assert!(serde_json::from_str::<ClientFrame>(&mem.frame_json).is_ok());
}
