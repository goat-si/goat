//! Integration tests for Wave 20-R R-20C + R-20D UniFFI facade (`composer_subagent_ffi`).

use goat2_client_ffi::composer_subagent_ffi::*;

fn sample_class_input(id: &str) -> FfiThreadChildClassificationInput {
    FfiThreadChildClassificationInput {
        thread_id: id.to_owned(),
        parent_thread_id: None,
        lineage_relationship: None,
        side_chat_of: None,
        launched_by_kind: None,
        launched_by_via: None,
        launched_by_thread_id: None,
        launched_by_environment_id: None,
        is_provider_native: false,
        is_pinned: false,
        organized_parent_mode: FfiOrganizedParentMode::Unspecified,
        organized_parent_thread_id: None,
    }
}

fn sample_fold_node(id: &str, machine: &str, updated_at_ms: i64) -> FfiThreadFoldNodeInput {
    FfiThreadFoldNodeInput {
        scoped_id: format!("{machine}:{id}"),
        raw_thread_id: id.to_owned(),
        machine_id: machine.to_owned(),
        classification: sample_class_input(id),
        is_archived: false,
        is_snoozed: false,
        is_settled: false,
        has_pending_approval: false,
        has_pending_input: false,
        has_child_attention: false,
        is_running: false,
        is_unread_or_woke: false,
        updated_at_ms,
        host_child_running: 0,
        host_child_needs_you: 0,
    }
}

fn sample_slash_ctx(surface: FfiComposerSurface) -> FfiComposerSlashContext {
    FfiComposerSlashContext {
        surface,
        has_thread: true,
        at_message_start: true,
        can_open_model: true,
        can_open_status: true,
        offers_board: true,
        allow_interaction_mode: true,
        provider_offers_plan: true,
        offers_side_chat: true,
        offers_fork: true,
        reserves_fork: true,
        offers_clear: true,
        offers_usage_limits: true,
        has_compactable_conversation: true,
        provider_driver: Some("claude".to_owned()),
        provider_commands: vec![
            FfiProviderSlashCommandInput {
                name: "compact".to_owned(),
                description: "Compact session".to_owned(),
            },
            FfiProviderSlashCommandInput {
                name: "review".to_owned(),
                description: "Code review".to_owned(),
            },
        ],
        skills: vec![FfiSlashSkillInput {
            name: "goat2".to_owned(),
            display_name: Some("GOAT 2".to_owned()),
            description: "Develop GOAT 2".to_owned(),
            aliases: vec!["dev".to_owned()],
        }],
    }
}

#[test]
fn ffi_r20c_classifier_tree_fold_mixed_summary_and_turn_cards() {
    let mut sub_in = sample_class_input("sub-1");
    sub_in.launched_by_kind = Some("launch".to_owned());
    sub_in.launched_by_via = Some("delegate_task".to_owned());
    sub_in.launched_by_thread_id = Some("root-1".to_owned());
    sub_in.launched_by_environment_id = Some("local".to_owned());
    let sub_out = classify_thread_child(sub_in);
    assert_eq!(sub_out.kind, FfiThreadChildKind::Subagent);
    assert_eq!(
        sub_out.subagent_origin,
        Some(FfiSubagentOrigin::RemoteDelegated)
    );
    assert!(sub_out.is_remote_delegated);
    assert!(sub_out.folds_under_launcher_row);

    // Local parentless delegate_task without environmentId is NOT remote-delegated and does NOT fold
    let mut local_del = sample_class_input("sub-local");
    local_del.launched_by_kind = Some("launch".to_owned());
    local_del.launched_by_via = Some("delegate_task".to_owned());
    local_del.launched_by_thread_id = Some("root-1".to_owned());
    let local_del_out = classify_thread_child(local_del);
    assert_eq!(local_del_out.kind, FfiThreadChildKind::Subagent);
    assert!(!local_del_out.is_remote_delegated);
    assert!(!local_del_out.folds_under_launcher_row);

    let root = sample_fold_node("root-1", "local", 500);
    let mut subthread = sample_fold_node("child-launch", "local", 400);
    subthread.classification.launched_by_kind = Some("launch".to_owned());
    subthread.classification.launched_by_via = Some("thread_launch".to_owned());
    subthread.classification.launched_by_thread_id = Some("root-1".to_owned());
    subthread.is_running = true;

    let mut delegated = sample_fold_node("child-task", "peer-2", 300);
    delegated.classification.launched_by_kind = Some("launch".to_owned());
    delegated.classification.launched_by_via = Some("delegate_task".to_owned());
    delegated.classification.launched_by_thread_id = Some("root-1".to_owned());
    delegated.classification.launched_by_environment_id = Some("local".to_owned());
    delegated.has_pending_input = true;

    let fold = fold_nested_thread_tree(
        vec![root, subthread, delegated],
        FfiThreadFoldOptions {
            include_active_local_subagents: false,
            max_indent_depth: 4,
        },
    );
    assert_eq!(fold.root_scoped_ids, vec!["local:root-1"]);
    assert_eq!(fold.nested_children.len(), 2);
    assert_eq!(fold.summaries.len(), 1);
    assert_eq!(fold.summaries[0].subthread_count, 1);
    assert_eq!(fold.summaries[0].subagent_count, 1);
    assert_eq!(fold.summaries[0].running, 1);
    assert_eq!(fold.summaries[0].needs_you, 1);

    // Host rollup preserves subagent count & clamps dots cleanly
    let rolled = summarize_mixed_fold_with_host_counts(
        fold.summaries[0].clone(),
        FfiHostChildCounts {
            total: 5,
            running: 2,
            needs_you: 1,
        },
    );
    assert_eq!(rolled.total_count, 5);
    assert_eq!(rolled.subthread_count, 4);
    assert_eq!(rolled.subagent_count, 1);
    assert_eq!(rolled.dots.len(), 5);

    // TurnThreadCards extraction + lazy kept result placement + lookup
    let omitted_call = FfiTurnThreadItemInput {
        run_id: Some("r1".to_owned()),
        item_id: "tool-1".to_owned(),
        item_type: "dynamic_tool".to_owned(),
        status: Some("completed".to_owned()),
        tool_name: Some("goat_thread_launch".to_owned()),
        input_json: Some(r#"{"title":"Remote Build"}"#.to_owned()),
        output_json: Some(r#"{"threadId":"t-remote"}"#.to_owned()),
        output_omitted: true,
        target_thread_id: None,
        title: None,
    };
    let targets = collect_turn_thread_targets(vec![omitted_call.clone()]);
    assert_eq!(targets.len(), 1);
    assert!(!targets[0].placed);
    assert_eq!(targets[0].source_item_id.as_deref(), Some("tool-1"));

    let mut hydrated = omitted_call;
    hydrated.output_omitted = false;
    hydrated.output_json =
        Some(r#"{"threadId":"t-remote","peerNodeId":"studio-1","host":"Mac Studio"}"#.to_owned());
    let place = kept_turn_thread_result_place("t-remote".to_owned(), hydrated).unwrap();
    assert_eq!(place.node_id.as_deref(), Some("studio-1"));
    assert_eq!(place.host.as_deref(), Some("Mac Studio"));

    let lookup = lookup_turn_thread_card_place(
        "t-remote".to_owned(),
        place.host,
        place.node_id,
        Some("local-1".to_owned()),
        vec![FfiKnownMachineEntry {
            node_id: "studio-1".to_owned(),
            name: "Mac Studio".to_owned(),
        }],
        None,
    );
    assert!(!lookup.ambiguous);
    assert_eq!(lookup.thread_id, "goat2-remote:studio-1:t-remote");
}

#[test]
fn ffi_r20d_triggers_slash_router_and_context_serializer() {
    // UTF-16 trigger detection + clean replacement
    let draft = "👋 안녕 @app:Saf";
    let end_utf16 = draft.encode_utf16().count() as u32;
    let trigger =
        composer_detect_canonical_trigger(draft.to_owned(), end_utf16, FfiComposerSurface::Thread)
            .unwrap();
    assert_eq!(trigger.kind, FfiCanonicalTriggerKind::Mention);
    assert_eq!(trigger.mention_prefix, Some(FfiCanonicalMentionPrefix::App));
    assert_eq!(trigger.query, "Saf");
    assert!(composer_should_fetch_computer_use_targets(
        trigger.raw_query.clone()
    ));
    assert!(!composer_should_fetch_computer_use_targets(String::new()));
    assert_eq!(composer_bare_at_categories(false).len(), 4);
    assert_eq!(composer_bare_at_categories(true).len(), 5);
    assert!(composer_is_currency_amount("9.99".to_owned()));
    assert!(!composer_is_cursor_in_markdown_code(
        "hello @file:a".to_owned(),
        13
    ));
    assert_eq!(
        composer_serialize_file_link("dir/a[1].rs".to_owned()),
        "[a&#91;1&#93;.rs](dir/a%5B1%5D.rs)"
    );

    let replaced = composer_replace_canonical_trigger(
        draft.to_owned(),
        trigger.range_start_utf16,
        trigger.range_end_utf16,
        "[Safari](goat-context://v1/app/app_safari)".to_owned(),
        true,
        true,
    );
    assert_eq!(
        replaced.text,
        "👋 안녕 [Safari](goat-context://v1/app/app_safari) "
    );

    // Slash menu + typed router
    let ctx = sample_slash_ctx(FfiComposerSurface::Thread);
    let menu = composer_build_slash_menu("rev".to_owned(), ctx.clone());
    assert_eq!(menu[0].label, "/review");
    assert!(menu[0].is_provider_command);

    assert_eq!(
        composer_route_slash_command("/side explain this".to_owned(), ctx.clone()),
        FfiComposerSlashRoute::OpenSideChat {
            prompt: "explain this".to_owned(),
        }
    );
    assert_eq!(
        composer_route_slash_command("/btw quick note".to_owned(), ctx.clone()),
        FfiComposerSlashRoute::OpenSideChat {
            prompt: "quick note".to_owned(),
        }
    );
    assert_eq!(
        composer_route_slash_command("/skill:goat2 check build".to_owned(), ctx),
        FfiComposerSlashRoute::PassThrough {
            text: "$goat2 check build".to_owned(),
        }
    );

    // Canonical Phone URI + <goat_context version="1"> send/extract/collapse/strip
    assert_eq!(
        composer_canonical_capability_uri(FfiComposerCapabilityKind::Phone),
        "goat-context://v1/phone-capability/capability_phone"
    );

    let prepared = composer_prepare_message_for_send(
        FfiComposerSendPath::SendInput,
        "Inspect [Phone](goat-context://v1/phone-capability/capability_phone) and [Safari](goat-context://v1/app/app_1)".to_owned(),
        vec![FfiComposerContextRecordInput {
            kind: FfiComposerContextRecordKind::App,
            mention_id: "app_1".to_owned(),
            primary_id: "com.apple.Safari".to_owned(),
            secondary_id: None,
            label: Some("Safari".to_owned()),
            secondary_label: None,
            url: None,
            browser_instance_id: None,
            machine_node_id: None,
            machine_name: None,
            always_attach: false,
        }],
        FfiComposerSendSerializeOptions {
            structured_records: true,
        },
    )
    .unwrap();
    assert_eq!(prepared.context_record_count, 1);
    assert_eq!(
        prepared.capabilities,
        vec![FfiComposerCapabilityKind::Phone]
    );
    assert!(prepared.text.contains("[@Safari](app:com.apple.Safari)"));
    assert!(prepared.text.contains("<goat_context version=\"1\">"));

    let extracted = composer_extract_goat_context_for_display(prepared.text.clone()).unwrap();
    assert!(
        extracted
            .text
            .contains("[Phone](goat-context://v1/phone-capability/capability_phone)")
    );

    let collapsed = composer_collapse_goat_context_for_draft(prepared.text.clone());
    assert!(collapsed.contains("[@Phone](capability:phone)"));

    let stripped = composer_strip_goat_context_envelope(prepared.text);
    assert!(!stripped.contains("<goat_context"));

    // Negative case: multiple bot targets rejected cleanly via typed FfiComposerContextError
    let err = composer_prepare_message_for_send(
        FfiComposerSendPath::GoatBotSend,
        "hi".to_owned(),
        vec![
            FfiComposerContextRecordInput {
                kind: FfiComposerContextRecordKind::Bot,
                mention_id: "b1".to_owned(),
                primary_id: "bot_1".to_owned(),
                secondary_id: None,
                label: None,
                secondary_label: None,
                url: None,
                browser_instance_id: None,
                machine_node_id: None,
                machine_name: None,
                always_attach: true,
            },
            FfiComposerContextRecordInput {
                kind: FfiComposerContextRecordKind::Bot,
                mention_id: "b2".to_owned(),
                primary_id: "bot_2".to_owned(),
                secondary_id: None,
                label: None,
                secondary_label: None,
                url: None,
                browser_instance_id: None,
                machine_node_id: None,
                machine_name: None,
                always_attach: true,
            },
        ],
        FfiComposerSendSerializeOptions {
            structured_records: true,
        },
    )
    .unwrap_err();
    assert_eq!(err, FfiComposerContextError::MultipleBotTargets);
}
