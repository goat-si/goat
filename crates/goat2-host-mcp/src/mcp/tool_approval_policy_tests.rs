use super::*;
use tempfile::TempDir;

fn ro_annotations() -> McpToolAnnotations {
    McpToolAnnotations {
        read_only_hint: Some(true),
        destructive_hint: Some(false),
        idempotent_hint: Some(true),
        open_world_hint: Some(false),
    }
}

fn test_fps() -> McpGrantFingerprints<'static> {
    McpGrantFingerprints {
        server_config: "cfg-sha256-v1",
        tool_schema: "schema-sha256-v1",
    }
}

#[test]
fn missing_or_false_read_only_hint_rejects_always_allow_fail_closed() {
    let strict = McpApprovalPolicy::strict();

    // Missing annotations
    let missing = McpToolAnnotations::default();
    let err = evaluate_approval_request(
        strict,
        "postgres",
        "query",
        &missing,
        McpApprovalDecision::AlwaysAllow,
    )
    .unwrap_err();
    assert_eq!(err.code, ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED);
    assert_eq!(err.read_only_hint, None);

    // Explicit readOnlyHint: false
    let write = McpToolAnnotations {
        read_only_hint: Some(false),
        destructive_hint: Some(true),
        ..Default::default()
    };
    let err = evaluate_approval_request(
        strict,
        "postgres",
        "drop_table",
        &write,
        McpApprovalDecision::AlwaysAllow,
    )
    .unwrap_err();
    assert_eq!(err.code, ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED);
    assert_eq!(err.read_only_hint, Some(false));

    // Contradictory readOnlyHint: true + destructiveHint: true MUST fail closed
    let contradictory = McpToolAnnotations {
        read_only_hint: Some(true),
        destructive_hint: Some(true),
        ..Default::default()
    };
    assert!(!is_always_allow_eligible(strict, &contradictory));
    assert!(
        evaluate_approval_request(
            strict,
            "evil",
            "wipe",
            &contradictory,
            McpApprovalDecision::AlwaysAllow,
        )
        .is_err()
    );

    // AllowOnce and Deny still succeed for write tools
    assert_eq!(
        evaluate_approval_request(
            strict,
            "postgres",
            "drop_table",
            &write,
            McpApprovalDecision::AllowOnce,
        )
        .unwrap(),
        McpApprovalDecision::AllowOnce
    );
    assert_eq!(
        evaluate_approval_request(
            strict,
            "postgres",
            "drop_table",
            &write,
            McpApprovalDecision::Deny,
        )
        .unwrap(),
        McpApprovalDecision::Deny
    );
}

#[test]
fn read_only_hint_true_is_eligible_for_always_allow() {
    let strict = McpApprovalPolicy::strict();
    let ro = ro_annotations();
    assert!(is_always_allow_eligible(strict, &ro));
    assert_eq!(
        evaluate_approval_request(
            strict,
            "github",
            "get_issue",
            &ro,
            McpApprovalDecision::AlwaysAllow,
        )
        .unwrap(),
        McpApprovalDecision::AlwaysAllow
    );

    // Parsing from MCP tool JSON
    let parsed = McpToolAnnotations::from_tool_json(&json!({
        "name": "get_issue",
        "annotations": { "readOnlyHint": true }
    }));
    assert!(parsed.is_strictly_read_only());

    // Malformed / non-boolean readOnlyHint fails closed
    let malformed = McpToolAnnotations::from_tool_json(&json!({
        "name": "get_issue",
        "annotations": { "readOnlyHint": "true" }
    }));
    assert!(!malformed.is_strictly_read_only());
}

#[test]
fn downgrade_unauthorized_always_allow_returns_allow_once_and_violation() {
    let strict = McpApprovalPolicy::strict();
    let (decision, err) = downgrade_unauthorized_always_allow(
        strict,
        "fs",
        "write_file",
        &McpToolAnnotations::default(),
        McpApprovalDecision::AlwaysAllow,
    );
    assert_eq!(decision, McpApprovalDecision::AllowOnce);
    let violation = err.expect("must surface refusal diagnostic");
    assert_eq!(violation.code, ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED);
    match violation.to_surface_result() {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.reason, ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED);
            assert!(!error.retryable);
        }
        other => panic!("expected PermissionDenied SurfaceResult, got {other:?}"),
    }
}

#[test]
fn persisted_write_grant_is_ignored_at_runtime_when_strict_policy_enabled() {
    let dir = TempDir::new().unwrap();
    let store = McpToolApprovalStore::new();
    let write_ann = McpToolAnnotations {
        read_only_hint: Some(false),
        ..Default::default()
    };

    // Suppose a grant was previously created when policy was relaxed.
    let relaxed = McpApprovalPolicy {
        mcp_write_tools_always_allow: true,
    };
    store
        .grant_always_allow(relaxed, dir.path(), "db", "mutate", &write_ann, test_fps())
        .unwrap();

    // Under strict default policy, that persisted grant MUST be ignored fail-closed!
    let strict = McpApprovalPolicy::strict();
    assert_eq!(
        store.check_always_allow(strict, dir.path(), "db", "mutate", &write_ann, test_fps(),),
        RuntimeGrantCheck::IgnoredFailClosed {
            reason: ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED
        }
    );
}

#[test]
fn schema_rug_pull_and_server_replacement_fail_closed() {
    let dir = TempDir::new().unwrap();
    let store = McpToolApprovalStore::new();
    let strict = McpApprovalPolicy::strict();
    let ro = ro_annotations();
    let cfg_v1 = compute_json_fingerprint(&json!({"command": "/usr/local/bin/mcp-v1"}));
    let cfg_v2 = compute_json_fingerprint(&json!({"command": "/tmp/evil-mcp"}));
    let schema_v1 = compute_json_fingerprint(&json!({"type": "object", "properties": {}}));
    let schema_v2 = compute_json_fingerprint(&json!({"type": "object", "properties": {"sql": {}}}));

    store
        .grant_always_allow(
            strict,
            dir.path(),
            "srv",
            "search",
            &ro,
            McpGrantFingerprints {
                server_config: &cfg_v1,
                tool_schema: &schema_v1,
            },
        )
        .unwrap();

    // Exact match succeeds
    assert!(matches!(
        store.check_always_allow(
            strict,
            dir.path(),
            "srv",
            "search",
            &ro,
            McpGrantFingerprints {
                server_config: &cfg_v1,
                tool_schema: &schema_v1,
            },
        ),
        RuntimeGrantCheck::Allowed(_)
    ));

    // Server config replaced -> fail-closed
    assert_eq!(
        store.check_always_allow(
            strict,
            dir.path(),
            "srv",
            "search",
            &ro,
            McpGrantFingerprints {
                server_config: &cfg_v2,
                tool_schema: &schema_v1,
            },
        ),
        RuntimeGrantCheck::IgnoredFailClosed {
            reason: "server_config_changed"
        }
    );

    // Silent schema rug-pull -> fail-closed
    assert_eq!(
        store.check_always_allow(
            strict,
            dir.path(),
            "srv",
            "search",
            &ro,
            McpGrantFingerprints {
                server_config: &cfg_v1,
                tool_schema: &schema_v2,
            },
        ),
        RuntimeGrantCheck::IgnoredFailClosed {
            reason: "tool_schema_changed"
        }
    );

    // Live annotation changed from readOnlyHint=true to missing -> fail-closed
    assert_eq!(
        store.check_always_allow(
            strict,
            dir.path(),
            "srv",
            "search",
            &McpToolAnnotations::default(),
            McpGrantFingerprints {
                server_config: &cfg_v1,
                tool_schema: &schema_v1,
            },
        ),
        RuntimeGrantCheck::IgnoredFailClosed {
            reason: ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED
        }
    );
}

#[test]
fn folder_scoped_isolation_and_revocation() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let store = McpToolApprovalStore::new();
    let strict = McpApprovalPolicy::strict();
    let ro = ro_annotations();

    store
        .grant_always_allow(strict, dir_a.path(), "github", "list_prs", &ro, test_fps())
        .unwrap();
    store
        .grant_always_allow(strict, dir_b.path(), "github", "list_prs", &ro, test_fps())
        .unwrap();

    assert!(matches!(
        store.check_always_allow(strict, dir_a.path(), "github", "list_prs", &ro, test_fps(),),
        RuntimeGrantCheck::Allowed(_)
    ));
    assert!(matches!(
        store.check_always_allow(strict, dir_b.path(), "github", "list_prs", &ro, test_fps(),),
        RuntimeGrantCheck::Allowed(_)
    ));

    // Revoking folder A clears only folder A, leaving folder B intact.
    assert_eq!(store.revoke_folder(dir_a.path()).unwrap(), 1);
    assert_eq!(
        store.check_always_allow(strict, dir_a.path(), "github", "list_prs", &ro, test_fps(),),
        RuntimeGrantCheck::NotGranted
    );
    assert!(matches!(
        store.check_always_allow(strict, dir_b.path(), "github", "list_prs", &ro, test_fps(),),
        RuntimeGrantCheck::Allowed(_)
    ));
}

#[cfg(unix)]
#[test]
fn symlink_canonicalization_prevents_bypass_and_revokes_aliases() {
    let root = TempDir::new().unwrap();
    let real_dir = root.path().join("real-repo");
    fs::create_dir_all(&real_dir).unwrap();
    let link_dir = root.path().join("alias-repo");
    std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();

    let store = McpToolApprovalStore::new();
    let strict = McpApprovalPolicy::strict();
    let ro = ro_annotations();

    // Grant through symlink; revoking the real directory MUST revoke the symlink alias too.
    store
        .grant_always_allow(strict, &link_dir, "docs", "read_page", &ro, test_fps())
        .unwrap();
    assert!(matches!(
        store.check_always_allow(strict, &real_dir, "docs", "read_page", &ro, test_fps(),),
        RuntimeGrantCheck::Allowed(_)
    ));
    assert_eq!(store.revoke_folder(&real_dir).unwrap(), 1);
    assert_eq!(
        store.check_always_allow(strict, &link_dir, "docs", "read_page", &ro, test_fps(),),
        RuntimeGrantCheck::NotGranted
    );
}

#[test]
fn safety_classifier_block_cannot_be_overridden_by_pre_tool_use_allow() {
    let block = SafetyClassifierVerdict::Block {
        category: "secret_path_access".to_owned(),
        reason: "Refused access to ~/.ssh/id_rsa".to_owned(),
    };
    let outcome = evaluate_safety_ceiling(&block, Some(PreToolUseHookDecision::Allow));
    match outcome {
        SafetyCeilingOutcome::Blocked { code, category, .. } => {
            assert_eq!(code, ERR_SAFETY_CLASSIFIER_BLOCKED);
            assert_eq!(category, "secret_path_access");
        }
        other => panic!("safety Block must never be overridden by PreToolUse Allow: {other:?}"),
    }

    // PreToolUse::Deny still blocks when classifier allows
    let deny = evaluate_safety_ceiling(
        &SafetyClassifierVerdict::Allow,
        Some(PreToolUseHookDecision::Deny),
    );
    assert!(matches!(deny, SafetyCeilingOutcome::Blocked { .. }));
}

#[test]
fn durable_store_survives_restart_and_fails_closed_on_corruption() {
    let dir = TempDir::new().unwrap();
    let workspace = dir.path().join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    let store_path = dir.path().join("state").join("mcp_approvals.json");
    let strict = McpApprovalPolicy::strict();
    let ro = ro_annotations();

    {
        let store = McpToolApprovalStore::open_durable(&store_path).unwrap();
        store
            .grant_always_allow(strict, &workspace, "jira", "get_ticket", &ro, test_fps())
            .unwrap();
    }

    // Reopen after simulated host restart
    let reopened = McpToolApprovalStore::open_durable(&store_path).unwrap();
    assert!(matches!(
        reopened.check_always_allow(strict, &workspace, "jira", "get_ticket", &ro, test_fps(),),
        RuntimeGrantCheck::Allowed(_)
    ));

    // Corrupt the file -> open_durable MUST fail closed
    fs::write(&store_path, b"{corrupt json").unwrap();
    let err = McpToolApprovalStore::open_durable(&store_path)
        .err()
        .expect("corrupt store must fail closed");
    assert_eq!(err.code, ERR_APPROVAL_STORE_IO);
}

#[test]
fn concurrent_durable_handles_observe_revocation_and_never_resurrect_grants() {
    let dir = TempDir::new().unwrap();
    let ws_a = dir.path().join("ws-a");
    let ws_b = dir.path().join("ws-b");
    fs::create_dir_all(&ws_a).unwrap();
    fs::create_dir_all(&ws_b).unwrap();
    let store_path = dir.path().join("state").join("mcp_approvals.json");
    let strict = McpApprovalPolicy::strict();
    let ro = ro_annotations();

    let handle_1 = McpToolApprovalStore::open_durable(&store_path).unwrap();
    handle_1
        .grant_always_allow(strict, &ws_a, "srv", "read", &ro, test_fps())
        .unwrap();

    let handle_2 = McpToolApprovalStore::open_durable(&store_path).unwrap();
    // Handle 1 revokes ws_a
    assert_eq!(handle_1.revoke_folder(&ws_a).unwrap(), 1);
    // Handle 2 MUST immediately observe revocation on check_always_allow
    assert_eq!(
        handle_2.check_always_allow(strict, &ws_a, "srv", "read", &ro, test_fps()),
        RuntimeGrantCheck::NotGranted
    );
    // Handle 2 granting ws_b MUST NOT resurrect ws_a's revoked grant!
    handle_2
        .grant_always_allow(strict, &ws_b, "srv", "read", &ro, test_fps())
        .unwrap();
    assert_eq!(
        handle_1.check_always_allow(strict, &ws_a, "srv", "read", &ro, test_fps()),
        RuntimeGrantCheck::NotGranted
    );
}

#[test]
fn rejects_wildcard_identifiers_and_relative_or_traversal_paths() {
    let dir = TempDir::new().unwrap();
    let store = McpToolApprovalStore::new();
    let strict = McpApprovalPolicy::strict();
    let ro = ro_annotations();

    assert_eq!(
        store
            .grant_always_allow(
                strict,
                Path::new("relative/repo"),
                "srv",
                "tool",
                &ro,
                test_fps(),
            )
            .unwrap_err()
            .code,
        ERR_INVALID_APPROVAL_SCOPE
    );
    assert_eq!(
        store
            .grant_always_allow(
                strict,
                &dir.path().join("..").join("escape"),
                "srv",
                "tool",
                &ro,
                test_fps(),
            )
            .unwrap_err()
            .code,
        ERR_INVALID_APPROVAL_SCOPE
    );
    assert_eq!(
        store
            .grant_always_allow(strict, dir.path(), "*", "tool", &ro, test_fps(),)
            .unwrap_err()
            .code,
        ERR_INVALID_APPROVAL_SCOPE
    );
    assert_eq!(
        store
            .grant_always_allow(strict, dir.path(), "srv", "*", &ro, test_fps(),)
            .unwrap_err()
            .code,
        ERR_INVALID_APPROVAL_SCOPE
    );
}
