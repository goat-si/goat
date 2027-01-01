use super::*;

fn remote(scope: RemoteMcpScope) -> RemoteExternalMcp {
    RemoteExternalMcp {
        grant_id: "grt_test_01".to_owned(),
        scope,
    }
}

#[test]
fn permanent_local_only_control_plane_hard_blocked_even_for_mcp_full() {
    let blocked_paths = [
        "account.status",
        "account.logout",
        "auth.create_token",
        "token.revoke",
        "remote_mcp.settings",
        "secret.list",
        "secret.fetch",
        "secret.set",
        "secret.create",
        "secret.rotate",
        "secret.delete",
        "secret.locate_peer_vault",
        "secret.read",
        "handoff.create",
        "machine.connect",
        "machine.trust",
        "machine.forget",
        "machine.cordon",
        "machine.uncordon",
        "machine.drain",
        "machine.complete_drain",
        "machine.hide",
        "machine.unhide",
        "machine.decommission",
        "machine.color_set",
        "ssh.host_add",
        "ssh.host_forget",
        "ssh.host_prepare",
        "ssh.thread_launch",
        "environment.settings_update",
        "appearance.theme_set",
        "provider.set_enabled",
        "provider.update",
        "provider.set_default",
        "provider.use",
        "provider.check",
        "skill.set_enabled",
        "bot.create",
        "bot.update",
        "project.create",
        "project.update",
        "project.delete",
        "project.clone",
        "thread.delete",
        "thread.delete_finished",
        "mcp_server.add",
    ];

    for scope in [
        RemoteMcpScope::Read,
        RemoteMcpScope::Act,
        RemoteMcpScope::Full,
    ] {
        let caller = remote(scope);
        for path in blocked_paths {
            let entry_val = entry(path)
                .cloned()
                .unwrap_or_else(|| json!({"path": path, "effect": "write"}));
            let err = check_remote_external_mcp_policy(&caller, path, &entry_val, None)
                .expect_err(&format!("{path} must be blocked for {scope}"));
            assert_eq!(err.code, ErrorCode::PermissionDenied);
            assert_eq!(
                err.reason, "local_only_control_plane",
                "path {path} under {scope} returned unexpected reason {}",
                err.reason
            );
        }
    }
}

#[test]
fn scope_levels_gate_reads_and_writes_correctly() {
    let read_entry = entry("thread.list").expect("thread.list in registry");
    let write_entry = entry("thread.send").expect("thread.send in registry");
    let mem_write = entry("memory.remember").expect("memory.remember in registry");

    let read_caller = remote(RemoteMcpScope::Read);
    assert!(
        check_remote_external_mcp_policy(&read_caller, "thread.list", read_entry, None).is_ok()
    );
    let err = check_remote_external_mcp_policy(&read_caller, "thread.send", write_entry, None)
        .expect_err("mcp:read must deny thread.send");
    assert_eq!(err.code, ErrorCode::PermissionDenied);
    assert_eq!(err.reason, "capability_denied");

    let act_caller = remote(RemoteMcpScope::Act);
    assert!(check_remote_external_mcp_policy(&act_caller, "thread.list", read_entry, None).is_ok());
    let err = check_remote_external_mcp_policy(&act_caller, "thread.send", write_entry, None)
        .expect_err("mcp:read mcp:act must fail closed on unapproved write");
    assert_eq!(err.code, ErrorCode::PermissionDenied);
    assert_eq!(err.reason, "approval_required");

    let full_caller = remote(RemoteMcpScope::Full);
    assert!(
        check_remote_external_mcp_policy(&full_caller, "thread.list", read_entry, None).is_ok()
    );
    assert!(
        check_remote_external_mcp_policy(&full_caller, "thread.send", write_entry, None).is_ok()
    );
    assert!(
        check_remote_external_mcp_policy(&full_caller, "memory.remember", mem_write, None).is_ok()
    );
}

#[test]
fn ssh_read_denied_under_mcp_read_but_allowed_under_act_and_full() {
    let ssh_list = entry("ssh.host_list").expect("ssh.host_list in registry");
    let err = check_remote_external_mcp_policy(
        &remote(RemoteMcpScope::Read),
        "ssh.host_list",
        ssh_list,
        None,
    )
    .expect_err("ssh.host_list denied for mcp:read");
    assert_eq!(err.reason, "capability_denied");

    assert!(
        check_remote_external_mcp_policy(
            &remote(RemoteMcpScope::Act),
            "ssh.host_list",
            ssh_list,
            None,
        )
        .is_ok()
    );
    assert!(
        check_remote_external_mcp_policy(
            &remote(RemoteMcpScope::Full),
            "ssh.host_list",
            ssh_list,
            None,
        )
        .is_ok()
    );
}

#[test]
fn remote_policy_intersects_outside_client_allowlist_fail_closed() {
    let disallowed_catalog_paths = [
        "device.list",
        "device.open",
        "device.close",
        "device.screenshot",
        "schedule.create",
        "schedule.update",
        "schedule.delete",
        "schedule.run",
        "workspace.write",
        "worktree.remove",
        "worktree.cleanup",
    ];

    for scope in [
        RemoteMcpScope::Read,
        RemoteMcpScope::Act,
        RemoteMcpScope::Full,
    ] {
        let caller = remote(scope);
        for path in disallowed_catalog_paths {
            let entry_val = entry(path).unwrap_or_else(|| panic!("{path} in registry"));
            assert!(
                check_remote_external_mcp_policy(&caller, path, entry_val, None).is_err(),
                "{path} must fail closed under Remote MCP scope {scope}"
            );
        }

        for (fake_path, effect) in [
            ("future.read_tool", "read"),
            ("future.write_tool", "write"),
            ("unknown.unlisted", "destructive"),
        ] {
            let fake_entry = json!({ "path": fake_path, "effect": effect });
            assert!(
                check_remote_external_mcp_policy(&caller, fake_path, &fake_entry, None).is_err(),
                "unknown tool {fake_path} ({effect}) must fail closed under {scope}"
            );
        }
    }

    for scope in [
        RemoteMcpScope::Read,
        RemoteMcpScope::Act,
        RemoteMcpScope::Full,
    ] {
        let caller = remote(scope);
        let client_grant = scope.to_client_token_grant(&caller.grant_id);
        for reg_entry in registry() {
            let path = reg_entry["path"].as_str().unwrap_or("");
            let effect = reg_entry["effect"].as_str();
            if check_remote_external_mcp_policy(&caller, path, reg_entry, None).is_ok() {
                assert!(
                    !is_local_only_control_plane(path, effect),
                    "remote policy allowed local-only tool {path} under {scope}"
                );
                assert!(
                    super::super::check_outside_client_policy(&client_grant, path, reg_entry, None)
                        .is_ok(),
                    "remote policy allowed non-outside-client tool {path} under {scope}"
                );
            }
        }
    }

    let legit_reads = [
        "thread.list",
        "thread.read",
        "project.list",
        "mailbox.read",
        "memory.read",
        "workspace.read",
    ];
    for path in legit_reads {
        let e = entry(path).unwrap_or_else(|| panic!("{path} in registry"));
        for scope in [
            RemoteMcpScope::Read,
            RemoteMcpScope::Act,
            RemoteMcpScope::Full,
        ] {
            assert!(
                check_remote_external_mcp_policy(&remote(scope), path, e, None).is_ok(),
                "legitimate read {path} must remain allowed under {scope}"
            );
        }
    }
    let legit_writes = [
        "thread.send",
        "thread.organize",
        "mailbox.register",
        "memory.remember",
    ];
    for path in legit_writes {
        let e = entry(path).unwrap_or_else(|| panic!("{path} in registry"));
        assert!(
            check_remote_external_mcp_policy(&remote(RemoteMcpScope::Full), path, e, None).is_ok(),
            "legitimate write {path} must remain allowed under mcp:full"
        );
    }
}

/// A new remote client's token is readable once: in the step that made it, in the answer of control.run.
#[test]
fn only_the_run_that_made_a_remote_token_shows_it() {
    let token = "g2mcp_new.secret-0123456789";
    let made = json!({"fleetRouting": {"token": token, "note": token}});
    let steps = json!([
        {"control": "fleet_routing", "result": made},
        {"control": "fleet_update_apply", "result": made},
    ]);
    for (path, shown) in [("control.run", 1), ("control.status", 0)] {
        let mut result = SurfaceResult::ok(json!({"message": token, "steps": steps}));
        redact_answer_remote_tokens(path, &mut result);
        let answer = json!(result);
        assert_eq!(answer.to_string().matches(token).count(), shown, "{answer}");
        let kept = answer.pointer("/value/steps/0/result/fleetRouting/token");
        assert_eq!(kept.unwrap() == token, shown == 1, "{answer}");
    }
}

#[test]
fn redact_json_remote_tokens_scrubs_top_level_nested_and_colliding_object_keys() {
    let prefix = crate::auth::REMOTE_MCP_TOKEN_PREFIX;
    let tok_a = format!("{prefix}grt01.aaaa1111bbbb2222");
    let tok_b = format!("{prefix}grt02.cccc3333dddd4444");
    let tok_c = format!("{prefix}grt03.eeee5555ffff6666");
    let tok_nested = format!("{prefix}grt04.gggg7777hhhh8888");
    let tok_val = format!("{prefix}grt05.iiii9999jjjj0000");

    let mut payload = json!({
        tok_a.clone(): 1,
        tok_b.clone(): 2,
        tok_c.clone(): 3,
        "g2mcp_enabled": true,
        "nested": [
            {
                tok_nested.clone(): {
                    "secret": format!("Bearer {tok_val}"),
                    "[REDACTED_G2MCP_TOKEN]": "existing",
                    tok_a.clone(): "colliding"
                }
            }
        ]
    });

    redact_json_remote_tokens(&mut payload);

    let serialized = serde_json::to_string(&payload).expect("serialize");
    for tok in [&tok_a, &tok_b, &tok_c, &tok_nested, &tok_val] {
        assert!(
            !serialized.contains(tok),
            "leaked token in redacted JSON: {serialized}"
        );
    }
    assert_eq!(payload["g2mcp_enabled"], json!(true));
    assert_eq!(payload["[REDACTED_G2MCP_TOKEN]"], json!(1));
    assert_eq!(payload["[REDACTED_G2MCP_TOKEN]#2"], json!(2));
    assert_eq!(payload["[REDACTED_G2MCP_TOKEN]#3"], json!(3));

    let inner = &payload["nested"][0]["[REDACTED_G2MCP_TOKEN]"];
    assert_eq!(inner["secret"], json!("Bearer [REDACTED_G2MCP_TOKEN]"));
    assert_eq!(inner["[REDACTED_G2MCP_TOKEN]"], json!("existing"));
    assert_eq!(inner["[REDACTED_G2MCP_TOKEN]#2"], json!("colliding"));

    let multi_key = format!("{tok_a}:{tok_b}");
    let mut ok_res = SurfaceResult::Ok {
        value: json!({ multi_key.clone(): tok_c.clone() }),
        meta: Some(json!({ tok_a.clone(): "meta_val" })),
        images: Vec::new(),
    };
    redact_surface_result_remote_tokens(&mut ok_res);
    let ok_json = serde_json::to_string(&ok_res).expect("serialize ok");
    for tok in [&tok_a, &tok_b, &tok_c] {
        assert!(!ok_json.contains(tok), "leaked token in Ok: {ok_json}");
    }
    if let SurfaceResult::Ok { value, meta, .. } = ok_res {
        assert_eq!(
            value["[REDACTED_G2MCP_TOKEN]:[REDACTED_G2MCP_TOKEN]"],
            json!("[REDACTED_G2MCP_TOKEN]")
        );
        assert_eq!(meta.unwrap()["[REDACTED_G2MCP_TOKEN]"], json!("meta_val"));
    }

    let mut err_res = SurfaceResult::Error {
        error: api::SurfaceError {
            code: ErrorCode::Internal,
            reason: "boom".to_owned(),
            message: format!("failed with {tok_a}"),
            retryable: false,
            details: Some(json!({ tok_b.clone(): tok_c.clone() })),
        },
    };
    redact_surface_result_remote_tokens(&mut err_res);
    let err_json = serde_json::to_string(&err_res).expect("serialize err");
    for tok in [&tok_a, &tok_b, &tok_c] {
        assert!(!err_json.contains(tok), "leaked token in Error: {err_json}");
    }

    let mut human_res = SurfaceResult::NeedsHuman {
        handoff: api::Handoff {
            handoff_id: "h1".to_owned(),
            approval: None,
            kind: "approval".to_owned(),
            title: format!("approve {tok_a}"),
            state: "pending".to_owned(),
            expires_at: None,
            target_path: "thread.send".to_owned(),
        },
        next: Some(api::NextCall {
            after: "approval".to_owned(),
            path: "thread.send".to_owned(),
            args: Some(json!({ tok_b.clone(): tok_c.clone() })),
        }),
        cell_abort: None,
    };
    redact_surface_result_remote_tokens(&mut human_res);
    let human_json = serde_json::to_string(&human_res).expect("serialize needs_human");
    for tok in [&tok_a, &tok_b, &tok_c] {
        assert!(
            !human_json.contains(tok),
            "leaked token in NeedsHuman: {human_json}"
        );
    }
}

#[tokio::test]
async fn scope_spawned_caller_context_preserves_remote_and_outside_client_across_spawn() {
    let expected_remote = remote(RemoteMcpScope::Full);
    let expected_client = expected_remote
        .scope
        .to_client_token_grant(&expected_remote.grant_id);

    let (observed_remote, observed_client) = ACTIVE_REMOTE_MCP
        .scope(
            Some(expected_remote.clone()),
            ACTIVE_OUTSIDE_CLIENT.scope(Some(expected_client.clone()), async {
                let spawned = super::super::scope_spawned_caller_context(async {
                    (
                        crate::auth::active_remote_mcp(),
                        crate::auth::active_outside_client(),
                    )
                });
                tokio::spawn(spawned).await.expect("spawned task completed")
            }),
        )
        .await;

    assert_eq!(observed_remote, Some(expected_remote));
    assert_eq!(observed_client, Some(expected_client));
}

#[test]
fn classify_remote_mcp_audit_outcome_marks_http_200_policy_denials_as_denied() {
    // HTTP 200 JSON-RPC tools/call returning SurfaceResult::Error(PermissionDenied) -> Denied!
    let denied_200 = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "isError": true,
            "structuredContent": {
                "status": "error",
                "error": {
                    "code": "permission_denied",
                    "reason": "local_only_control_plane",
                    "message": "Tool secret.read is local-only"
                }
            }
        }
    });
    assert_eq!(
        classify_remote_mcp_outcome(200, &denied_200),
        (
            goat2_host_kit::remote_audit::RemoteAuditOutcome::Denied,
            Some("local_only_control_plane".to_owned()),
        )
    );

    // HTTP 200 JSON-RPC tools/call returning non-permission error -> Error with static reason.
    let err_200 = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "result": {
            "isError": true,
            "structuredContent": {
                "status": "error",
                "error": {
                    "code": "invalid_request",
                    "reason": "invalid_params",
                    "message": "bad args"
                }
            }
        }
    });
    assert_eq!(
        classify_remote_mcp_outcome(200, &err_200),
        (
            goat2_host_kit::remote_audit::RemoteAuditOutcome::Error,
            Some("invalid_params".to_owned()),
        )
    );

    // HTTP 403 method not allowed -> Denied.
    let err_403 = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "error": { "code": -32601, "message": "not allowed" }
    });
    assert_eq!(
        classify_remote_mcp_outcome(403, &err_403),
        (
            goat2_host_kit::remote_audit::RemoteAuditOutcome::Denied,
            Some("jsonrpc_-32601".to_owned()),
        )
    );

    // HTTP 200 clean result -> Ok.
    let ok_200 = json!({
        "jsonrpc": "2.0",
        "id": 4,
        "result": { "tools": [] }
    });
    assert_eq!(
        classify_remote_mcp_outcome(200, &ok_200),
        (goat2_host_kit::remote_audit::RemoteAuditOutcome::Ok, None)
    );

    // Metadata extraction resolves surface.call target path and extracts only threadId/projectId.
    let body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "name": "goat_call",
            "arguments": {
                "path": "thread.send",
                "args": {
                    "threadId": "thr_99",
                    "projectId": "prj_88",
                    "text": "SUPER_SECRET_PROMPT"
                }
            }
        }
    }))
    .unwrap();
    let (action, thread_id, project_id) = extract_remote_mcp_audit_meta(&body);
    assert_eq!(action, "tools/call:thread.send");
    assert_eq!(thread_id.as_deref(), Some("thr_99"));
    assert_eq!(project_id.as_deref(), Some("prj_88"));
}

/// An MCP client outside GOAT is asked for the same rights as for provider.set_default, and is told the same.
#[test]
fn provider_use_asks_outside_clients_for_what_provider_set_default_asks() {
    use crate::auth::{ClientTokenGrant, ClientTokenMode, SCOPE_PROVIDERS_MANAGE};
    let args = json!({"driver": "codex", "instanceId": "codex", "clientRequestId": "k"});
    let mut reasons = Vec::new();
    for (mode, scopes) in [
        (
            ClientTokenMode::ReadOnly,
            vec![SCOPE_PROVIDERS_MANAGE.to_owned()],
        ),
        (ClientTokenMode::FullAccess, Vec::new()),
        (
            ClientTokenMode::FullAccess,
            vec![SCOPE_PROVIDERS_MANAGE.to_owned()],
        ),
    ] {
        let client = ClientTokenGrant {
            token_id: "t".into(),
            label: "Outside".into(),
            mode,
            scopes,
        };
        let refused = |path: &str| {
            let entry = entry(path).unwrap_or_else(|| panic!("{path} is in the catalog"));
            let error = crate::mcp::check_outside_client_policy(&client, path, entry, Some(&args))
                .unwrap_err();
            (error.code, error.reason, error.message.replace(path, ""))
        };
        assert_eq!(refused("provider.use"), refused("provider.set_default"));
        reasons.push(refused("provider.use").1);
    }
    assert_eq!(
        reasons,
        [
            "capability_denied",
            "capability_denied",
            "thread_credential_required"
        ]
    );
}

/// Calls for a machine that keeps failing are stopped for provider.use as for every other provider tool.
#[test]
fn provider_use_on_another_machine_is_guarded_by_its_circuit() {
    let on = |host: &str| {
        let args =
            json!({"driver": "codex", "instanceId": "codex", "clientRequestId": "k", "host": host});
        crate::mcp::circuit_key_for_call("provider.use", &args)
    };
    assert!(on("device-b").is_some());
    assert!(on("local").is_none());
}
