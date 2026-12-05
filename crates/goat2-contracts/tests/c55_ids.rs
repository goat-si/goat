use goat2_contracts::ClientFrame;
use serde_json::json;

#[test]
fn client_ids_are_nonempty_and_bounded_in_utf16() {
    let schema = goat2_contracts::codegen::schema_value::<ClientFrame>();
    let branches = schema["oneOf"].as_array().unwrap();
    let mut checked = 0;
    for branch in branches {
        for field in ["reqId", "clientRequestId", "subId"] {
            if let Some(property) = branch["properties"].get(field) {
                let variant = &branch["properties"]["type"]["const"];
                assert_eq!(property["minLength"], 1, "{variant} {field} minLength");
                assert_eq!(property["maxLength"], 256, "{variant} {field} maxLength");
                checked += 1;
            }
        }
    }
    assert!(checked > 100, "missing frame ID schemas: {checked}");
    // These are the frames emitted by the web long-thread watch/reconnect regression.
    let validator = jsonschema::validator_for(&schema).unwrap();
    for sub_id in ["thread-2", "thread-4"] {
        let frame = json!({"type":"subscribe_thread", "subId":sub_id, "threadId":"t".repeat(1000), "after":null});
        assert!(validator.is_valid(&frame));
        assert!(serde_json::from_value::<ClientFrame>(frame).is_ok());
    }

    for (frame, fields) in [
        (
            json!({"type":"update_limit_recovery","reqId":"r","clientRequestId":"c","threadId":"t","expectedRunId":"run","resetAt":null,"action":"resume_now"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"create_project","reqId":"r","clientRequestId":"c","title":"t"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"update_project","reqId":"r","clientRequestId":"c","projectId":"p"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"delete_project","reqId":"r","clientRequestId":"c","projectId":"p"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"forget_machine","reqId":"r","clientRequestId":"c","nodeId":"device-a"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"browse_directory","reqId":"r","clientRequestId":"c","partialPath":"~/"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"trust_machine","reqId":"r","clientRequestId":"c","penNodeId":"bbbbbbbbbbbbbbbbbbbbbbbbbb","deviceId":"device-a"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"create_phone_invite","reqId":"r","clientRequestId":"c"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"answer_phone_pairing","reqId":"r","clientRequestId":"c","pairingId":"cccccccccccccccccccccccccc","accept":true}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"cancel_phone_invite","reqId":"r","clientRequestId":"c","inviteId":"0Fh_z1uKAGoODu_-"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"create_attachment_upload_url","reqId":"r","clientRequestId":"c","threadId":"t",
                "attachment":{"type":"image","name":"a.png","mimeType":"image/png","sizeBytes":10}}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"list_computer_use_apps","reqId":"r","clientRequestId":"c","threadId":"thread-1"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"list_desktop_apps","reqId":"r","clientRequestId":"c"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"revoke_computer_use_app","reqId":"r","clientRequestId":"c","threadId":"thread-1","app":"Notes"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"computer_use_permissions","reqId":"r","clientRequestId":"c"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"remove_phones","reqId":"r","clientRequestId":"c","phoneIds":["aaaaaaaaaaaaaaaaaaaaaaaaaa"]}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"open_project_folder","reqId":"r","clientRequestId":"c","workspaceRoot":"/w"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"stop_agents","reqId":"r","clientRequestId":"c","threadId":"t",
                "targets":[{"kind":"thread","threadId":"child","expectedRunId":"run"}]}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"delete_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"retry_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"update_settings","reqId":"r","clientRequestId":"c","future":true}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"subscribe_providers","subId":"s"}),
            vec!["subId"],
        ),
        (
            json!({"type":"subscribe_storage_cleanup","subId":"s"}),
            vec!["subId"],
        ),
        (
            json!({"type":"run_storage_cleanup","reqId":"r","clientRequestId":"c"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"subscribe_memory","subId":"s"}),
            vec!["subId"],
        ),
        (
            json!({"type":"memory_list_files","reqId":"r","clientRequestId":"c"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"memory_read_file","reqId":"r","clientRequestId":"c","path":"user/prefs.md"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"memory_write_file","reqId":"r","clientRequestId":"c","path":"user/prefs.md","content":"# Prefs\n"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"memory_search","reqId":"r","clientRequestId":"c","query":"rust"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"memory_forget","reqId":"r","clientRequestId":"c","memoryId":"mem-1"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"memory_sync_now","reqId":"r","clientRequestId":"c"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"memory_compact","reqId":"r","clientRequestId":"c"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"memory_rebuild_index","reqId":"r","clientRequestId":"c"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"respond_worktree_cleanup_preview","reqId":"r","clientRequestId":"c","previewId":"p","response":"seen"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"get_thread_workspace_status","reqId":"r","clientRequestId":"c","threadId":"t"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"list_worktrees","reqId":"r","clientRequestId":"c"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"remove_worktree","reqId":"r","clientRequestId":"c","path":"/repo/wt"}),
            vec!["reqId", "clientRequestId"],
        ),
        (
            json!({"type":"restore_thread_workspace","reqId":"r","clientRequestId":"c","threadId":"t","mode":"restore"}),
            vec!["reqId", "clientRequestId"],
        ),
        (json!({"type":"subscribe_fleet","subId":"s"}), vec!["subId"]),
    ] {
        for field in fields {
            for (id, valid) in [
                ("".to_string(), false),
                ("a".repeat(256), true),
                ("a".repeat(257), false),
                ("😀".repeat(128), true),
                ("😀".repeat(129), false),
            ] {
                let mut input = frame.clone();
                input[field] = json!(id);
                let result = serde_json::from_value::<ClientFrame>(input);
                assert_eq!(result.is_ok(), valid, "{field} {result:?}");
                if let Err(error) = result {
                    assert_eq!(error.to_string(), "invalid client frame");
                }
            }
        }
    }
}

#[test]
fn workspace_file_command_ids_obey_the_same_bounds() {
    for kind in [
        "workspace_read_file",
        "workspace_write_file",
        "workspace_asset_url",
        "workspace_git_status",
    ] {
        let mut frame = json!({"type":kind, "reqId":"r", "clientRequestId":"c", "cwd":"/work/repo", "relativePath":"a.txt"});
        if kind == "workspace_write_file" {
            frame["contents"] = json!("x");
            frame["threadId"] = json!("thread-1");
        }
        if kind == "workspace_git_status" {
            frame.as_object_mut().unwrap().remove("relativePath");
        }
        for field in ["reqId", "clientRequestId"] {
            for (id, valid) in [
                ("".to_string(), false),
                ("a".repeat(256), true),
                ("a".repeat(257), false),
                ("😀".repeat(128), true),
                ("😀".repeat(129), false),
            ] {
                let mut value = frame.clone();
                value[field] = json!(id);
                let result = serde_json::from_value::<ClientFrame>(value);
                assert_eq!(result.is_ok(), valid, "{kind} {field}: {result:?}");
                if let Err(error) = result {
                    assert_eq!(error.to_string(), "invalid client frame");
                }
            }
        }
    }
}

#[test]
fn workspace_search_ids_obey_the_same_bounds() {
    for frame in [
        json!({"type":"workspace_search_entries", "reqId":"r", "clientRequestId":"c",
            "input": {"cwd":"/work/repo", "query":"lib", "limit": 5}}),
        json!({"type":"workspace_search_contents", "reqId":"r", "clientRequestId":"c",
            "input": {"cwd":"/work/repo", "query":"fn", "limit": 5, "caseSensitive": false,
            "wholeWord": false, "useRegex": false}}),
    ] {
        for field in ["reqId", "clientRequestId"] {
            for (id, valid) in [
                ("".to_string(), false),
                ("a".repeat(256), true),
                ("a".repeat(257), false),
                ("😀".repeat(128), true),
                ("😀".repeat(129), false),
            ] {
                let mut value = frame.clone();
                value[field] = json!(id);
                let result = serde_json::from_value::<ClientFrame>(value);
                assert_eq!(result.is_ok(), valid, "{frame} {field}: {result:?}");
                if let Err(error) = result {
                    assert_eq!(error.to_string(), "invalid client frame");
                }
            }
        }
    }
}
