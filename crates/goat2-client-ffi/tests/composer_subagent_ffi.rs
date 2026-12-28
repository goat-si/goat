//! Integration tests for Wave 20-R R-20C + R-20D UniFFI facade (`composer_subagent_ffi`).

use goat2_client_ffi::composer_subagent_ffi::*;

fn structured_options() -> FfiComposerSendSerializeOptions {
    FfiComposerSendSerializeOptions {
        structured_records: true,
        keep_thread_links: false,
        target_environment_id: None,
    }
}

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
        ..Default::default()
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
            bot_id: None,
            bot_name: None,
        }],
        structured_options(),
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
                bot_id: None,
                bot_name: None,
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
                bot_id: None,
                bot_name: None,
            },
        ],
        structured_options(),
    )
    .unwrap_err();
    assert_eq!(err, FfiComposerContextError::MultipleBotTargets);
}

#[test]
fn ffi_r2_links_become_records_and_round_trip() {
    let thread =
        composer_serialize_thread_link("Fix login".to_owned(), "thr_a".to_owned()).unwrap();
    assert_eq!(thread, "[Fix login](goat-thread://v1/thr_a)");
    let app =
        composer_serialize_app_link("Code".to_owned(), "com.microsoft.VSCode".to_owned()).unwrap();
    assert_eq!(app, "[Code](goat-context://v1/app/com.microsoft.VSCode)");
    assert_eq!(
        composer_serialize_thread_link("x".to_owned(), "a/b".to_owned()),
        None
    );
    assert_eq!(
        composer_serialize_app_link("x".to_owned(), String::new()),
        None
    );

    let draft = format!("{thread} in {app}");
    let prepared = composer_prepare_message_for_send(
        FfiComposerSendPath::SendInput,
        draft.clone(),
        Vec::new(),
        structured_options(),
    )
    .unwrap();
    assert_eq!(prepared.context_record_count, 2);
    assert_eq!(
        prepared.text,
        "[Thread: Fix login](thread:thr_a) in [@Code](app:com.microsoft.VSCode)"
    );

    let kept = composer_prepare_message_for_send(
        FfiComposerSendPath::StartThread,
        "[T](goat-thread://v1/goat2-remote:node-1:thr_a)".to_owned(),
        Vec::new(),
        FfiComposerSendSerializeOptions {
            keep_thread_links: true,
            target_environment_id: Some("node-1".to_owned()),
            ..structured_options()
        },
    )
    .unwrap();
    assert_eq!(kept.text, "[T](goat-thread://v1/goat2-remote:node-1:thr_a)");
    assert_eq!(kept.context_record_count, 1);
    assert!(!kept.has_remote_thread_context);

    let mention = composer_parse_mention_query("goat-thread://v1/thr_a".to_owned());
    assert_eq!(mention.prefix, Some(FfiCanonicalMentionPrefix::Thread));
    assert_eq!(mention.query, "thr_a");
    let long = "@app:com.microsoft.VisualStudioCode.Insiders";
    let trigger = composer_detect_canonical_trigger(
        long.to_owned(),
        long.len() as u32,
        FfiComposerSurface::NewTask,
    )
    .unwrap();
    assert_eq!(trigger.query, "com.microsoft.VisualStudioCode.Insiders");
}

#[test]
fn ffi_r2_turn_cards_carry_model_and_provider_labels() {
    let created = FfiTurnThreadItemInput {
        run_id: Some("r".to_owned()),
        item_id: "i1".to_owned(),
        item_type: "thread_created".to_owned(),
        target_thread_id: Some("thr_a".to_owned()),
        target_model: Some("sonnet".to_owned()),
        target_provider_instance_id: Some("codex".to_owned()),
        target_machine_name: Some("Studio".to_owned()),
        target_machine_node_id: Some("node-1".to_owned()),
        launched_via: Some("delegate_task".to_owned()),
        ..Default::default()
    };
    let started = FfiTurnThreadItemInput {
        run_id: Some("r".to_owned()),
        item_id: "i2".to_owned(),
        item_type: "dynamic_tool".to_owned(),
        status: Some("completed".to_owned()),
        tool_name: Some("goat_task_create".to_owned()),
        input_json: Some("{}".to_owned()),
        output_json: Some(
            r#"{"childThreadId":"thr_b","started":{"model":"opus","providerInstanceId":"claudeAgent"}}"#
                .to_owned(),
        ),
        ..Default::default()
    };
    let cards = collect_turn_thread_targets(vec![created, started]);
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0].model_label.as_deref(), Some("sonnet"));
    assert_eq!(cards[0].provider_label.as_deref(), Some("codex"));
    assert_eq!(cards[0].host.as_deref(), Some("Studio"));
    assert_eq!(cards[0].node_id.as_deref(), Some("node-1"));
    assert!(cards[0].placed && cards[0].is_subagent);
    assert_eq!(cards[1].thread_id, "thr_b");
    assert_eq!(cards[1].model_label.as_deref(), Some("opus"));
    assert_eq!(cards[1].provider_label.as_deref(), Some("claudeAgent"));
}

#[test]
fn ffi_r2_fold_reports_unfolded_and_escaped_children() {
    let mut owner = sample_fold_node("owner", "local", 100);
    owner.is_snoozed = true;
    let launched = |id: &str, updated_at_ms: i64| {
        let mut node = sample_fold_node(id, "local", updated_at_ms);
        node.classification.launched_by_kind = Some("launch".to_owned());
        node.classification.launched_by_thread_id = Some("owner".to_owned());
        node
    };
    let quiet = launched("quiet", 90);
    let mut pinned = launched("pinned", 80);
    pinned.classification.is_pinned = true;
    let mut running = launched("running", 70);
    running.is_running = true;
    let mut subagent = sample_fold_node("sub", "local", 60);
    subagent.classification.parent_thread_id = Some("owner".to_owned());
    subagent.is_running = true;

    let fold = fold_nested_thread_tree(
        vec![owner, quiet, pinned, running, subagent],
        FfiThreadFoldOptions {
            include_active_local_subagents: false,
            max_indent_depth: 4,
        },
    );
    assert_eq!(
        fold.root_scoped_ids,
        vec!["local:owner", "local:pinned", "local:running"]
    );
    assert_eq!(fold.hidden_subagent_ids, vec!["local:sub"]);
    let counts = |total| FfiLaunchUnfoldedSummary {
        parent_scoped_id: "local:owner".to_owned(),
        total,
        running: 1,
        attention: 0,
    };
    assert_eq!(fold.unfolded_by_parent, vec![counts(2)]);
    assert_eq!(fold.unfolded_escaped_by_parent, vec![counts(1)]);
    assert_eq!(
        fold.escaped_children,
        vec![FfiEscapedLaunchChild {
            scoped_id: "local:running".to_owned(),
            parent_scoped_id: "local:owner".to_owned(),
            kind: FfiThreadChildKind::LaunchedSubthread,
            state: FfiLaunchChildState::Working,
            lift: Some(FfiLaunchLift::Working),
        }]
    );
    let group = summarize_mixed_fold_with_unfolded(
        fold.summaries[0].clone(),
        FfiHostChildCounts {
            total: 3,
            running: 1,
            needs_you: 0,
        },
        fold.unfolded_by_parent[0].clone(),
    );
    assert_eq!(group.summary_text, "1 thread");
}

#[test]
fn ffi_r2_scoring_takes_several_weighted_fields() {
    let field = |text: &str, weight: f64| FfiWeightedSearchField {
        text: text.to_owned(),
        weight,
    };
    let fields = vec![field("goat repo", 0.6), field("Mac Studio", 0.5)];
    let score = |query: &str| {
        composer_score_trigger_fields(
            query.to_owned(),
            "Thread".to_owned(),
            Vec::new(),
            fields.clone(),
        )
    };
    assert_eq!(score("goat"), Some(0.92 * 0.6));
    assert_eq!(score("mac"), Some(0.92 * 0.5));
    assert_eq!(score("zzz"), None);

    let row = |id: &str, primary: &str, prior: f64| FfiComposerRankCandidate {
        id: id.to_owned(),
        primary: primary.to_owned(),
        aliases: Vec::new(),
        secondary: fields.clone(),
        prior,
        sort_key: None,
    };
    let ranked = composer_rank_trigger_candidates(
        "mac".to_owned(),
        vec![row("field", "Thread", 3.0), row("name", "Mac", 1.0)],
    );
    let order: Vec<(&str, u32)> = ranked.iter().map(|r| (r.id.as_str(), r.index)).collect();
    assert_eq!(order, vec![("name", 1), ("field", 0)]);
    assert_eq!(ranked[0].score, 101.0);
}

#[test]
fn ffi_send_cards_name_the_bot_and_the_message() {
    let cards = collect_turn_thread_targets(vec![FfiTurnThreadItemInput {
        run_id: Some("r1".to_owned()),
        item_id: "tool-1".to_owned(),
        item_type: "dynamic_tool".to_owned(),
        status: Some("completed".to_owned()),
        tool_name: Some("goat.goat_call".to_owned()),
        input_json: Some(r#"{"path":"thread.send"}"#.to_owned()),
        output_json: Some(
            r#"{"threadId":"thr_b","threads":[{"threadId":"thr_b","threadKind":"bot","botId":"bot_1","botName":"GOAT","messagePreview":"Ship it"}]}"#.to_owned(),
        ),
        output_omitted: true,
        ..Default::default()
    }]);
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].target_bot_id.as_deref(), Some("bot_1"));
    assert_eq!(cards[0].target_bot_name.as_deref(), Some("GOAT"));
    assert!(cards[0].target_is_bot);
    assert_eq!(cards[0].message_preview.as_deref(), Some("Ship it"));
}

fn skill(name: &str, source: &str) -> FfiSkillRankInput {
    FfiSkillRankInput {
        name: name.to_owned(),
        display_name: None,
        description: String::new(),
        aliases: Vec::new(),
        path: String::new(),
        scope: None,
        source: Some(source.to_owned()),
        harness_id: None,
        also_in: Vec::new(),
        also_in_harnesses: Vec::new(),
        plugin_name: None,
        provider_driver: None,
        enabled: None,
        user_invocable: None,
    }
}

#[test]
fn the_skill_menus_cross_the_ffi_boundary_with_their_zones() {
    let grok = FfiSkillRankInput {
        harness_id: Some("grok".to_owned()),
        also_in_harnesses: vec!["pi".to_owned()],
        ..skill("lint", "agents")
    };
    let plugin = FfiSkillRankInput {
        plugin_name: Some("codexclaw".to_owned()),
        ..skill("lint", "codex")
    };
    let off = FfiSkillRankInput {
        enabled: Some(false),
        ..skill("lint-off", "codex")
    };
    let hidden = FfiSkillRankInput {
        user_invocable: Some(false),
        ..skill("lint-hidden", "codex")
    };
    let skills = vec![grok, plugin, off, hidden];
    let context = FfiSkillRankContext {
        provider_driver: Some("codex".to_owned()),
        usage: Vec::new(),
        now_ms: 0,
    };
    let rows = composer_rank_skill_menu("lint".to_owned(), skills.clone(), context.clone());
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].index, rows[0].zone), (1, FfiSkillZone::Available));
    assert_eq!(rows[0].badge.as_deref(), Some("codexclaw"));
    assert_eq!((rows[1].index, rows[1].zone), (0, FfiSkillZone::Other));
    assert_eq!(rows[1].source, FfiSkillSourceKind::Harness);
    assert_eq!(rows[1].harness_id.as_deref(), Some("grok"));
    assert_eq!(
        (rows[1].badge.as_deref(), rows[1].also_in_count),
        (Some("Grok"), 1)
    );
    assert_ne!(rows[0].id, rows[1].id);

    let commands = vec![FfiProviderSlashCommandInput {
        name: "lint-all".to_owned(),
        description: String::new(),
    }];
    let menu = composer_rank_slash_menu("lint".to_owned(), commands, skills, context);
    assert_eq!(menu.commands, vec![0]);
    assert_eq!(menu.skills, rows);
}

#[test]
fn picks_and_the_bot_category_cross_the_ffi_boundary() {
    let usage = composer_record_mention_pick(Vec::new(), "tab:1".to_owned(), 5);
    let usage = composer_record_mention_pick(usage, "bot:goat".to_owned(), 5);
    assert_eq!(usage[1].picked_at_ms, vec![5]);
    let later = 5 + 2 * 86_400_000;
    assert_eq!(
        composer_rank_recent_mentions(usage, later),
        vec!["bot:goat", "tab:1"]
    );

    let bot = composer_parse_mention_query("bot:goat".to_owned());
    assert_eq!(bot.prefix, Some(FfiCanonicalMentionPrefix::Bot));
    assert_eq!(bot.query, "goat");
}
