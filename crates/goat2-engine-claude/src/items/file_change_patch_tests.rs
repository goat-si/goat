use super::*;

#[test]
fn edit_mid_turn_synthesizes_inline_patch_and_counts() {
    let body = tool_body(
        "Edit",
        &json!({
            "file_path": "/repo/src/lib.rs",
            "old_string": "fn main() {\n    old();\n}\n",
            "new_string": "fn main() {\n    new_a();\n    new_b();\n}\n"
        }),
        None,
        false,
    );
    match body {
        TurnItemBody::FileChange {
            file_name,
            additions,
            deletions,
            patch,
            patch_omitted,
            changes,
            ..
        } => {
            assert_eq!(file_name, "/repo/src/lib.rs");
            assert_eq!((additions, deletions), (Some(2), Some(1)));
            assert_eq!(patch_omitted, None);
            assert_eq!(
                changes
                    .as_ref()
                    .and_then(|c| c.first())
                    .map(|c| c.operation.as_str()),
                Some("update")
            );
            let patch = patch.expect("inline patch on mid-turn Edit");
            assert!(
                patch.contains("diff --git a/repo/src/lib.rs b/repo/src/lib.rs"),
                "{patch}"
            );
            assert!(patch.contains("--- a/repo/src/lib.rs"), "{patch}");
            assert!(patch.contains("+++ b/repo/src/lib.rs"), "{patch}");
            assert!(patch.contains("@@ -1,3 +1,4 @@"), "{patch}");
            assert!(
                patch.contains("\n-    old();\n+    new_a();\n+    new_b();\n"),
                "{patch}"
            );
        }
        other => panic!("expected FileChange: {other:?}"),
    }

    // Insert into empty old_string.
    let inserted = tool_body(
        "Edit",
        &json!({
            "file_path": "/repo/src/empty.rs",
            "old_string": "",
            "new_string": "line1\nline2\n"
        }),
        None,
        false,
    );
    match inserted {
        TurnItemBody::FileChange {
            additions,
            deletions,
            patch: Some(patch),
            patch_omitted: None,
            ..
        } => {
            assert_eq!((additions, deletions), (Some(2), Some(0)));
            assert!(patch.contains("@@ -0,0 +1,2 @@\n+line1\n+line2"), "{patch}");
        }
        other => panic!("expected FileChange insert patch: {other:?}"),
    }

    // Delete all lines with empty new_string.
    let deleted = tool_body(
        "Edit",
        &json!({
            "file_path": "/repo/src/gone.rs",
            "old_string": "line1\nline2\n",
            "new_string": ""
        }),
        None,
        false,
    );
    match deleted {
        TurnItemBody::FileChange {
            additions,
            deletions,
            patch: Some(patch),
            patch_omitted: None,
            ..
        } => {
            assert_eq!((additions, deletions), (Some(0), Some(2)));
            assert!(patch.contains("@@ -1,2 +0,0 @@\n-line1\n-line2"), "{patch}");
        }
        other => panic!("expected FileChange delete patch: {other:?}"),
    }
}

#[test]
fn multi_edit_mid_turn_synthesizes_combined_patch_and_counts() {
    let body = tool_body(
        "MultiEdit",
        &json!({
            "file_path": "/repo/src/multi.rs",
            "edits": [
                {
                    "old_string": "let a = 1;\n",
                    "new_string": "let a = 10;\nlet a2 = 11;\n"
                },
                {
                    "old_string": "same\n",
                    "new_string": "same\n"
                },
                {},
                {
                    "old_string": "let b = 2;\n",
                    "new_string": "let b = 20;\n"
                }
            ]
        }),
        None,
        false,
    );
    match body {
        TurnItemBody::FileChange {
            file_name,
            additions,
            deletions,
            patch: Some(patch),
            patch_omitted: None,
            ..
        } => {
            assert_eq!(file_name, "/repo/src/multi.rs");
            assert_eq!((additions, deletions), (Some(3), Some(2)));
            assert_eq!(patch.matches("diff --git ").count(), 1, "{patch}");
            assert!(
                    patch.starts_with(
                        "diff --git a/repo/src/multi.rs b/repo/src/multi.rs\n--- a/repo/src/multi.rs\n+++ b/repo/src/multi.rs\n"
                    ),
                    "{patch}"
                );
            assert!(
                patch.contains("-let a = 1;\n+let a = 10;\n+let a2 = 11;"),
                "{patch}"
            );
            assert!(patch.contains("-let b = 2;\n+let b = 20;"), "{patch}");
            assert!(!patch.contains("same"), "{patch}");
        }
        other => panic!("expected MultiEdit FileChange with patch: {other:?}"),
    }
}

#[test]
fn write_mid_turn_synthesizes_new_file_patch_and_counts() {
    let body = tool_body(
        "Write",
        &json!({
            "file_path": "/repo/src/new.rs",
            "content": "pub fn hi() {}\npub fn bye() {}\n"
        }),
        None,
        false,
    );
    match body {
        TurnItemBody::FileChange {
            file_name,
            additions,
            deletions,
            patch: Some(patch),
            patch_omitted: None,
            changes,
            ..
        } => {
            assert_eq!(file_name, "/repo/src/new.rs");
            assert_eq!((additions, deletions), (Some(2), Some(0)));
            assert_eq!(
                changes
                    .as_ref()
                    .and_then(|c| c.first())
                    .map(|c| c.operation.as_str()),
                Some("update")
            );
            assert_eq!(
                patch,
                "diff --git a/repo/src/new.rs b/repo/src/new.rs\nnew file mode 100644\n--- /dev/null\n+++ b/repo/src/new.rs\n@@ -0,0 +1,2 @@\n+pub fn hi() {}\n+pub fn bye() {}"
            );
        }
        other => panic!("expected Write FileChange with patch: {other:?}"),
    }

    // Empty content still emits a valid new-file header without an empty hunk.
    let empty = tool_body(
        "Write",
        &json!({
            "file_path": "/repo/empty.txt",
            "content": ""
        }),
        None,
        false,
    );
    match empty {
        TurnItemBody::FileChange {
            additions,
            deletions,
            patch: Some(patch),
            patch_omitted: None,
            ..
        } => {
            assert_eq!((additions, deletions), (Some(0), Some(0)));
            assert_eq!(
                patch,
                "diff --git a/repo/empty.txt b/repo/empty.txt\nnew file mode 100644\n--- /dev/null\n+++ b/repo/empty.txt"
            );
        }
        other => panic!("expected empty Write FileChange with header: {other:?}"),
    }
}

#[test]
fn completion_with_structured_patch_and_create_result() {
    let structured_edit = json!({
        "structuredPatch": [
            {
                "oldStart": 42,
                "oldLines": 3,
                "newStart": 42,
                "newLines": 4,
                "lines": [
                    " fn f() {",
                    "-    old();",
                    "+    new_one();",
                    "+    new_two();",
                    " }"
                ]
            }
        ]
    });
    let body = tool_body(
        "Edit",
        &json!({
            "file_path": "/repo/src/lib.rs",
            "old_string": "    old();",
            "new_string": "    new_one();\n    new_two();"
        }),
        Some(&structured_edit),
        false,
    );
    match body {
        TurnItemBody::FileChange {
            additions,
            deletions,
            patch: Some(patch),
            patch_omitted: None,
            ..
        } => {
            assert_eq!((additions, deletions), (Some(2), Some(1)));
            assert!(
                patch.contains("diff --git a/repo/src/lib.rs b/repo/src/lib.rs"),
                "{patch}"
            );
            assert!(patch.contains("@@ -42,3 +42,4 @@"), "{patch}");
            assert!(
                patch.contains(" fn f() {\n-    old();\n+    new_one();\n+    new_two();\n }"),
                "{patch}"
            );
        }
        other => panic!("expected structuredPatch FileChange: {other:?}"),
    }

    // Create completion with empty structuredPatch synthesizes from structured.content.
    let structured_create = json!({
        "type": "create",
        "content": "line 1\nline 2\n",
        "structuredPatch": []
    });
    let created = tool_body(
        "Write",
        &json!({"file_path": "/repo/src/created.rs"}),
        Some(&structured_create),
        false,
    );
    match created {
        TurnItemBody::FileChange {
            additions,
            deletions,
            patch: Some(patch),
            patch_omitted: None,
            changes,
            ..
        } => {
            assert_eq!((additions, deletions), (Some(2), Some(0)));
            assert_eq!(
                changes
                    .as_ref()
                    .and_then(|c| c.first())
                    .map(|c| c.operation.as_str()),
                Some("create")
            );
            assert!(patch.contains("new file mode 100644"), "{patch}");
            assert!(patch.contains("--- /dev/null"), "{patch}");
            assert!(
                patch.contains("@@ -0,0 +1,2 @@\n+line 1\n+line 2"),
                "{patch}"
            );
        }
        other => panic!("expected create FileChange: {other:?}"),
    }
}

#[test]
fn file_change_patch_redacts_secrets_across_added_deleted_and_structured() {
    let deleted_sk = format!("sk-{}", "C".repeat(24));
    let deleted_jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl";
    let gh_token = format!("ghp_{}", "A".repeat(36));
    let sk_token = format!("sk-{}", "B".repeat(24));
    let aws_key = "AKIAIOSFODNN7EXAMPLE";
    let bearer_secret = "super_secret_bearer_token_12345";
    let json_secret = "super_secret_api_key_value_99";

    let old_string = format!("{deleted_sk}\n{deleted_jwt}\nconst keep = 1;\n");
    let new_string = format!(
        "const gh = \"{gh_token}\";\nconst oa = \"{sk_token}\";\nconst aws = \"{aws_key}\";\nAuthorization: Bearer {bearer_secret}\n\"api_key\": \"{json_secret}\"\nconst keep = 1;\n"
    );
    let body = tool_body(
        "Edit",
        &json!({
            "file_path": "/repo/cfg.ts",
            "old_string": old_string,
            "new_string": new_string
        }),
        None,
        false,
    );
    match body {
        TurnItemBody::FileChange {
            patch: Some(patch),
            patch_omitted: None,
            ..
        } => {
            for leak in [
                deleted_sk.as_str(),
                deleted_jwt,
                gh_token.as_str(),
                sk_token.as_str(),
                aws_key,
                bearer_secret,
                json_secret,
            ] {
                assert!(!patch.contains(leak), "{leak} leaked in {patch}");
            }
            assert!(patch.contains("-[REDACTED]\n-[REDACTED]\n"), "{patch}");
            assert!(patch.contains("[REDACTED]"), "{patch}");
        }
        other => panic!("expected redacted Edit patch: {other:?}"),
    }

    // Structured patches also go through prefix-stripping redaction.
    let structured = json!({
        "structuredPatch": [{
            "oldStart": 1,
            "oldLines": 1,
            "newStart": 1,
            "newLines": 1,
            "lines": [
                format!("-{deleted_sk}"),
                format!("+{gh_token}")
            ]
        }]
    });
    let structured_body = tool_body(
        "Edit",
        &json!({"file_path": "/repo/cfg.ts"}),
        Some(&structured),
        false,
    );
    match structured_body {
        TurnItemBody::FileChange {
            patch: Some(patch),
            patch_omitted: None,
            ..
        } => {
            assert!(!patch.contains(&deleted_sk), "{patch}");
            assert!(!patch.contains(&gh_token), "{patch}");
            assert!(patch.contains("-[REDACTED]\n+[REDACTED]"), "{patch}");
        }
        other => panic!("expected redacted structuredPatch: {other:?}"),
    }

    // Contiguous same-prefix runs catch multi-line patterns in real prefixed `+` and `-` hunks.
    let multiline_body = tool_body(
        "Edit",
        &json!({
            "file_path": "/repo/secrets.json",
            "old_string": "{\n  \"api_key\":\n  \"old_multiline_secret_12345\"\n}\n",
            "new_string": "{\n  \"api_key\":\n  \"new_multiline_secret_67890\"\n}\n"
        }),
        None,
        false,
    );
    match multiline_body {
        TurnItemBody::FileChange {
            patch: Some(patch),
            patch_omitted: None,
            ..
        } => {
            assert!(
                !patch.contains("old_multiline_secret_12345"),
                "deleted multi-line secret leaked in {patch}"
            );
            assert!(
                !patch.contains("new_multiline_secret_67890"),
                "added multi-line secret leaked in {patch}"
            );
            assert!(patch.contains("[REDACTED]"), "{patch}");
        }
        other => panic!("expected redacted multi-line Edit patch: {other:?}"),
    }
}

#[test]
fn failed_and_staged_file_changes_omit_unapplied_patches() {
    let edit_input = json!({
        "file_path": "/repo/app.rs",
        "old_string": "let a = 1;\n",
        "new_string": "let a = 2;\n"
    });
    let failed = tool_body("Edit", &edit_input, None, true);
    assert!(
        matches!(
            failed,
            TurnItemBody::FileChange {
                patch: None,
                patch_omitted: None,
                ..
            }
        ),
        "failed Edit must not synthesize an unapplied diff: {failed:?}"
    );

    let staged_result = json!({
        "staged": true,
        "filePath": "/repo/app.rs",
        "structuredPatch": [{
            "oldStart": 1,
            "oldLines": 1,
            "newStart": 1,
            "newLines": 1,
            "lines": ["-let a = 1;", "+let a = 2;"]
        }]
    });
    let staged = tool_body("Edit", &edit_input, Some(&staged_result), false);
    assert!(
        matches!(
            staged,
            TurnItemBody::FileChange {
                patch: None,
                patch_omitted: None,
                ..
            }
        ),
        "staged Edit must not emit a patch: {staged:?}"
    );
}

#[test]
fn file_change_patch_enforces_size_caps() {
    // Just over 64 KiB (goes through redaction then size cap).
    let medium = format!("{}\n", "x".repeat(FILE_CHANGE_PATCH_MAX_BYTES + 1024));
    let medium_body = tool_body(
        "Write",
        &json!({"file_path": "/repo/medium.txt", "content": medium}),
        None,
        false,
    );
    assert!(
        matches!(
            medium_body,
            TurnItemBody::FileChange {
                additions: Some(1),
                deletions: Some(0),
                patch: None,
                patch_omitted: Some(true),
                ..
            }
        ),
        "{medium_body:?}"
    );

    // Over 128 KiB (fast-path cap before redaction).
    let huge = format!("{}\n", "y".repeat(FILE_CHANGE_PATCH_MAX_BYTES * 2 + 1024));
    let huge_body = tool_body(
        "Write",
        &json!({"file_path": "/repo/huge.txt", "content": huge}),
        None,
        false,
    );
    assert!(
        matches!(
            huge_body,
            TurnItemBody::FileChange {
                additions: Some(1),
                deletions: Some(0),
                patch: None,
                patch_omitted: Some(true),
                ..
            }
        ),
        "{huge_body:?}"
    );

    // Structured patches enforce both caps too.
    let medium_structured = json!({
        "structuredPatch": [{
            "oldStart": 1,
            "oldLines": 0,
            "newStart": 1,
            "newLines": 1,
            "lines": [format!("+{}", "z".repeat(FILE_CHANGE_PATCH_MAX_BYTES + 1024))]
        }]
    });
    let structured_over_64 = tool_body(
        "Edit",
        &json!({"file_path": "/repo/s64.txt"}),
        Some(&medium_structured),
        false,
    );
    assert!(
        matches!(
            structured_over_64,
            TurnItemBody::FileChange {
                patch: None,
                patch_omitted: Some(true),
                ..
            }
        ),
        "{structured_over_64:?}"
    );

    let huge_structured = json!({
        "structuredPatch": [{
            "oldStart": 1,
            "oldLines": 0,
            "newStart": 1,
            "newLines": 1,
            "lines": [format!("+{}", "w".repeat(FILE_CHANGE_PATCH_MAX_BYTES * 2 + 1024))]
        }]
    });
    let structured_over_128 = tool_body(
        "Edit",
        &json!({"file_path": "/repo/s128.txt"}),
        Some(&huge_structured),
        false,
    );
    assert!(
        matches!(
            structured_over_128,
            TurnItemBody::FileChange {
                patch: None,
                patch_omitted: Some(true),
                ..
            }
        ),
        "{structured_over_128:?}"
    );
}

#[test]
fn file_change_non_synthesizable_and_noop_return_no_patch() {
    for (tool, input) in [
        (
            "Edit",
            json!({
                "file_path": "/repo/same.rs",
                "old_string": "same\n",
                "new_string": "same\n"
            }),
        ),
        (
            "MultiEdit",
            json!({
                "file_path": "/repo/same.rs",
                "edits": [{"old_string": "same", "new_string": "same"}]
            }),
        ),
        (
            "NotebookEdit",
            json!({
                "notebook_path": "/repo/nb.ipynb",
                "new_source": "print('hi')"
            }),
        ),
        ("Edit", json!({})),
    ] {
        let body = tool_body(tool, &input, None, false);
        assert!(
            matches!(
                body,
                TurnItemBody::FileChange {
                    additions: None,
                    deletions: None,
                    patch: None,
                    patch_omitted: None,
                    ..
                }
            ),
            "{tool} {input}: {body:?}"
        );
    }
}
