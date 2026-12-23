use super::*;

fn base_class_input(id: &str) -> ThreadChildClassificationInput {
    ThreadChildClassificationInput {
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
        organized_parent_mode: OrganizedParentMode::Unspecified,
        organized_parent_thread_id: None,
    }
}

pub(super) fn base_fold_node(id: &str, machine: &str, updated_at_ms: i64) -> ThreadFoldNodeInput {
    ThreadFoldNodeInput {
        scoped_id: format!("{machine}:{id}"),
        raw_thread_id: id.to_owned(),
        machine_id: machine.to_owned(),
        classification: base_class_input(id),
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

fn base_slash_ctx(surface: ComposerSurface) -> ComposerSlashContext {
    ComposerSlashContext {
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
        provider_driver: Some("codex".to_owned()),
        provider_commands: vec![
            ProviderSlashCommandInput {
                name: "compact".to_owned(),
                description: "Compact conversation".to_owned(),
            },
            ProviderSlashCommandInput {
                name: "goal".to_owned(),
                description: "Run autonomous goal loop".to_owned(),
            },
            ProviderSlashCommandInput {
                name: "fork".to_owned(),
                description: "Provider fork".to_owned(),
            },
        ],
        skills: vec![
            SlashSkillInput {
                name: "cxc-loop".to_owned(),
                display_name: Some("CXC Loop".to_owned()),
                description: "Scoped HOTL completion loop".to_owned(),
                aliases: vec!["loop".to_owned()],
            },
            SlashSkillInput {
                name: "goat:deploy".to_owned(),
                display_name: None,
                description: "Deploy release".to_owned(),
                aliases: vec![],
            },
        ],
    }
}

// ============================================================================
// R-20C: Classifier, Nested Tree Fold, Mixed Summaries, TurnThreadCards
// ============================================================================

#[test]
fn classifies_root_sidechat_subagent_and_launched_subthread() {
    // 1. Root
    let root = classify_thread_child(&base_class_input("t-root"));
    assert_eq!(root.kind, ThreadChildKind::Root);
    assert_eq!(root.subagent_origin, None);
    assert!(!root.folds_under_launcher_row);
    assert!(!root.hidden_from_top_level_list);

    // 2. SideChat wins even if parent or launchedBy is set
    let mut sc = base_class_input("t-side");
    sc.side_chat_of = Some("t-root".to_owned());
    sc.parent_thread_id = Some("t-root".to_owned());
    let sc_res = classify_thread_child(&sc);
    assert_eq!(sc_res.kind, ThreadChildKind::SideChat);
    assert!(sc_res.hidden_from_top_level_list);
    assert!(!sc_res.folds_under_launcher_row);

    // 3. Local parent subagent beats launchedBy (`cardShell.test.ts:42`)
    let mut local_sub = base_class_input("t-sub");
    local_sub.parent_thread_id = Some("t-root".to_owned());
    local_sub.launched_by_kind = Some("launch".to_owned());
    local_sub.launched_by_via = Some("thread_launch".to_owned());
    local_sub.launched_by_thread_id = Some("t-root".to_owned());
    let local_res = classify_thread_child(&local_sub);
    assert_eq!(local_res.kind, ThreadChildKind::Subagent);
    assert_eq!(local_res.subagent_origin, Some(SubagentOrigin::LocalParent));
    assert!(local_res.hidden_from_top_level_list);
    assert!(!local_res.folds_under_launcher_row);

    // 4. Remote delegate_task subagent (`parent == null && via == delegate_task`)
    let mut remote_sub = base_class_input("t-rsub");
    remote_sub.launched_by_kind = Some("launch".to_owned());
    remote_sub.launched_by_via = Some("delegate_task".to_owned());
    remote_sub.launched_by_thread_id = Some("t-root".to_owned());
    remote_sub.launched_by_environment_id = Some("mac-studio".to_owned());
    let remote_res = classify_thread_child(&remote_sub);
    assert_eq!(remote_res.kind, ThreadChildKind::Subagent);
    assert_eq!(
        remote_res.subagent_origin,
        Some(SubagentOrigin::RemoteDelegated)
    );
    assert!(remote_res.is_remote_delegated);
    assert!(remote_res.folds_under_launcher_row);

    // 5. Provider-native subagent
    let mut native_sub = base_class_input("t-native");
    native_sub.is_provider_native = true;
    let native_res = classify_thread_child(&native_sub);
    assert_eq!(native_res.kind, ThreadChildKind::Subagent);
    assert_eq!(
        native_res.subagent_origin,
        Some(SubagentOrigin::ProviderNative)
    );

    // 6. Lineage subagent
    let mut lin_sub = base_class_input("t-lin");
    lin_sub.lineage_relationship = Some("Subagent".to_owned());
    let lin_res = classify_thread_child(&lin_sub);
    assert_eq!(lin_res.kind, ThreadChildKind::Subagent);
    assert_eq!(
        lin_res.subagent_origin,
        Some(SubagentOrigin::LineageSubagent)
    );

    // 7. Launched subthread (`launchedBy.kind == launch && via != delegate_task`)
    let mut launched = base_class_input("t-launch");
    launched.launched_by_kind = Some("launch".to_owned());
    launched.launched_by_via = Some("thread_launch".to_owned());
    launched.launched_by_thread_id = Some("t-root".to_owned());
    let launch_res = classify_thread_child(&launched);
    assert_eq!(launch_res.kind, ThreadChildKind::LaunchedSubthread);
    assert!(launch_res.folds_under_launcher_row);
    assert!(!launch_res.hidden_from_top_level_list);
}

#[test]
fn fold_tree_bridges_hidden_subagent_counts_mixed_fold_and_breaks_cycles() {
    let owner = base_fold_node("owner", "local", 100);

    // Hidden idle local subagent under owner
    let mut hidden_sub = base_fold_node("sub-hidden", "local", 90);
    hidden_sub.classification.parent_thread_id = Some("owner".to_owned());

    // Thread launched by the hidden subagent -> must bridge up to `owner`
    let mut bridged = base_fold_node("launched-via-sub", "local", 95);
    bridged.classification.launched_by_kind = Some("launch".to_owned());
    bridged.classification.launched_by_via = Some("thread_launch".to_owned());
    bridged.classification.launched_by_thread_id = Some("sub-hidden".to_owned());
    bridged.is_running = true;

    // Remote delegated subagent under owner needing approval (must sort FIRST!)
    let mut remote_sub = base_fold_node("remote-sub", "peer-b", 80);
    remote_sub.classification.launched_by_kind = Some("launch".to_owned());
    remote_sub.classification.launched_by_via = Some("delegate_task".to_owned());
    remote_sub.classification.launched_by_thread_id = Some("owner".to_owned());
    remote_sub.classification.launched_by_environment_id = Some("local".to_owned());
    remote_sub.has_pending_approval = true;

    // 2-node cycle -> both stay top-level roots
    let mut cyc_a = base_fold_node("cyc-a", "local", 50);
    cyc_a.classification.launched_by_kind = Some("launch".to_owned());
    cyc_a.classification.launched_by_thread_id = Some("cyc-b".to_owned());
    let mut cyc_b = base_fold_node("cyc-b", "local", 40);
    cyc_b.classification.launched_by_kind = Some("launch".to_owned());
    cyc_b.classification.launched_by_thread_id = Some("cyc-a".to_owned());

    let res = fold_nested_thread_tree(
        &[owner, hidden_sub, bridged, remote_sub, cyc_a, cyc_b],
        ThreadFoldOptions::default(),
    );

    assert_eq!(
        res.root_scoped_ids,
        vec!["local:owner", "local:cyc-a", "local:cyc-b"]
    );
    assert_eq!(res.hidden_subagent_ids, vec!["local:sub-hidden"]);
    assert_eq!(res.nested_children.len(), 2);
    // Attention sorts before Working
    assert_eq!(res.nested_children[0].scoped_id, "peer-b:remote-sub");
    assert_eq!(res.nested_children[0].kind, ThreadChildKind::Subagent);
    assert_eq!(res.nested_children[1].scoped_id, "local:launched-via-sub");
    assert_eq!(
        res.nested_children[1].kind,
        ThreadChildKind::LaunchedSubthread
    );

    assert_eq!(res.summaries.len(), 1);
    let sum = &res.summaries[0];
    assert_eq!(sum.parent_scoped_id, "local:owner");
    assert_eq!(sum.subthread_count, 1);
    assert_eq!(sum.subagent_count, 1);
    assert_eq!(sum.total_count, 2);
    assert_eq!(sum.running, 1);
    assert_eq!(sum.needs_you, 1);
    assert_eq!(
        sum.summary_text,
        "1 thread · 1 subagent · 1 running · 1 needs you"
    );
    assert_eq!(
        res.lift_by_parent_id.get("local:owner"),
        Some(&LaunchLift::Approval)
    );
}

#[test]
fn fold_tree_caps_visual_indent_at_four_and_escapes_snoozed_launcher() {
    // 6-level deep chain
    let mut chain = Vec::new();
    for i in 0..=6 {
        let mut node = base_fold_node(&format!("d{i}"), "local", 100 - i as i64);
        if i > 0 {
            node.classification.organized_parent_mode = OrganizedParentMode::Parent;
            node.classification.organized_parent_thread_id = Some(format!("d{}", i - 1));
        }
        chain.push(node);
    }
    let res = fold_nested_thread_tree(&chain, ThreadFoldOptions::default());
    assert_eq!(res.nested_children.len(), 6);
    assert_eq!(res.nested_children[5].depth, 6);
    assert_eq!(res.nested_children[5].visual_indent_depth, 4);

    // Snoozed parent releases running child
    let mut snoozed_parent = base_fold_node("p-snooze", "local", 100);
    snoozed_parent.is_snoozed = true;
    let mut running_child = base_fold_node("c-run", "local", 99);
    running_child.classification.launched_by_kind = Some("launch".to_owned());
    running_child.classification.launched_by_thread_id = Some("p-snooze".to_owned());
    running_child.is_running = true;
    let escaped = fold_nested_thread_tree(
        &[snoozed_parent, running_child],
        ThreadFoldOptions::default(),
    );
    assert_eq!(
        escaped.root_scoped_ids,
        vec!["local:p-snooze", "local:c-run"]
    );
    assert!(escaped.nested_children.is_empty());
}

#[test]
fn turn_thread_cards_deduplicates_merges_and_resolves_machines() {
    let items = vec![
        TurnThreadItemInput {
            run_id: Some("run-1".to_owned()),
            item_id: "i1".to_owned(),
            item_type: "thread_created".to_owned(),
            status: None,
            tool_name: None,
            input_json: None,
            output_json: None,
            output_omitted: false,
            target_thread_id: Some("thr-a".to_owned()),
            title: Some("Worker A".to_owned()),
            ..Default::default()
        },
        TurnThreadItemInput {
            run_id: Some("run-1".to_owned()),
            item_id: "i2".to_owned(),
            item_type: "dynamic_tool".to_owned(),
            status: Some("completed".to_owned()),
            tool_name: Some("mcp__goat__goat_call".to_owned()),
            input_json: Some(r#"{"path":"task.create","args":{"title":"Worker A"}}"#.to_owned()),
            output_json: Some(
                r#"{"status":"ok","value":{"threadId":"thr-a","peerNodeId":"peer-b","host":"Mac Studio"}}"#
                    .to_owned(),
            ),
            output_omitted: false,
            target_thread_id: None,
            title: None,
            ..Default::default()
        },
        TurnThreadItemInput {
            run_id: Some("run-1".to_owned()),
            item_id: "i3".to_owned(),
            item_type: "dynamic_tool".to_owned(),
            status: Some("completed".to_owned()),
            tool_name: Some("goat_thread_send".to_owned()),
            input_json: Some(r#"{"threadId":"thr-a"}"#.to_owned()),
            output_json: Some(
                r#"{"threadId":"thr-a","peerNodeId":"peer-b","host":"Mac Studio"}"#.to_owned(),
            ),
            output_omitted: false,
            target_thread_id: None,
            title: None,
            ..Default::default()
        },
    ];

    let targets = collect_turn_thread_targets(&items);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].thread_id, "thr-a");
    assert_eq!(targets[0].via, TurnThreadCardVia::Launch);
    assert!(targets[0].is_subagent);
    assert!(targets[0].placed);
    assert_eq!(targets[0].node_id.as_deref(), Some("peer-b"));

    let known = vec![
        KnownMachineEntry {
            node_id: "peer-a".to_owned(),
            name: "Laptop".to_owned(),
        },
        KnownMachineEntry {
            node_id: "peer-b".to_owned(),
            name: "Mac Studio".to_owned(),
        },
        KnownMachineEntry {
            node_id: "peer-c".to_owned(),
            name: "Mac Studio".to_owned(),
        },
    ];
    let exact = lookup_turn_thread_card_place(
        "thr-a",
        Some("Mac Studio"),
        Some("peer-b"),
        Some("peer-a"),
        &known,
        None,
    );
    assert!(!exact.ambiguous);
    assert_eq!(exact.machine_node_id.as_deref(), Some("peer-b"));
    assert_eq!(exact.thread_id, "goat2-remote:peer-b:thr-a");

    // Duplicate machine name with no node_id fails closed (`ambiguous = true`).
    let ambig = lookup_turn_thread_card_place(
        "thr-a",
        Some("Mac Studio"),
        None,
        Some("peer-a"),
        &known,
        None,
    );
    assert!(ambig.ambiguous);
    assert_eq!(ambig.machine_node_id, None);
}

// ============================================================================
// R-20D: Triggers (UTF-16 safe), Slash Menu & Router, Context Serializer
// ============================================================================

#[test]
fn trigger_parser_handles_utf16_emoji_korean_currency_code_and_prefixes() {
    // Emoji (2 UTF-16 code units, 4 UTF-8 bytes) + Korean (1 UTF-16 unit, 3 UTF-8 bytes)
    let text = "🚀 한글 @file:src/main.rs";
    let cursor_utf16 = text.encode_utf16().count() as u32;
    let m = detect_composer_trigger(text, cursor_utf16, ComposerSurface::Thread).unwrap();
    assert_eq!(m.kind, ComposerTriggerKind::Mention);
    assert_eq!(m.mention_prefix, Some(MentionPrefixKind::File));
    assert_eq!(m.query, "src/main.rs");
    // "🚀 " (3 UTF-16) + "한글 " (3 UTF-16) = 6 UTF-16 units before '@'
    assert_eq!(m.range_start_utf16, 6);
    assert_eq!(m.range_end_utf16, cursor_utf16);

    // Replace cleanly with file link (UTF-16 safe)
    let replaced = replace_trigger_range_cleanly(
        text,
        m.range_start_utf16,
        m.range_end_utf16,
        &serialize_composer_file_link("src/main.rs"),
        true,
        true,
    );
    assert_eq!(replaced.text, "🚀 한글 [main.rs](src/main.rs) ");
    assert_eq!(
        replaced.cursor_utf16,
        replaced.text.encode_utf16().count() as u32
    );

    // Currency amounts must NOT trigger `$` skill menu
    for money in ["$5", "$10k", "$9.99", "($5)", "€100", "$1e3", "$.50", "$!"] {
        let end = money.encode_utf16().count() as u32;
        assert_eq!(
            detect_composer_trigger(money, end, ComposerSurface::Thread),
            None,
            "expected no skill trigger for {money}"
        );
    }

    // Valid `$` skill triggers (including paren boundary and Unicode currency symbol)
    let s1 = "Run ($cxc-loop";
    let sm = detect_composer_trigger(s1, s1.len() as u32, ComposerSurface::Thread).unwrap();
    assert_eq!(sm.kind, ComposerTriggerKind::Skill);
    assert_eq!(sm.query, "cxc-loop");

    // Suppressed inside inline code & fenced code blocks (even inside blockquotes!)
    let inline_code = "Check `$cxc` and `@file:a";
    let pos_inside_inline = "Check `$cxc".len() as u32;
    assert_eq!(
        detect_composer_trigger(inline_code, pos_inside_inline, ComposerSurface::Thread),
        None
    );
    let fenced = "> ```rust\n> @file:a";
    assert_eq!(
        detect_composer_trigger(fenced, fenced.len() as u32, ComposerSurface::Thread),
        None
    );

    // Bare `@` never fetches CUA apps; `@app:` and `@q` do.
    assert!(!should_fetch_computer_use_targets(""));
    assert!(!should_fetch_computer_use_targets("file:foo"));
    assert!(should_fetch_computer_use_targets("app:"));
    assert!(should_fetch_computer_use_targets("safari"));

    // `#` works on Thread, suppressed on BotChat
    let pr = "Fix (#123";
    assert_eq!(
        detect_composer_trigger(pr, pr.len() as u32, ComposerSurface::Thread)
            .unwrap()
            .kind,
        ComposerTriggerKind::PullRequest
    );
    assert_eq!(
        detect_composer_trigger(pr, pr.len() as u32, ComposerSurface::BotChat),
        None
    );

    // Path words suppress `/`
    assert_eq!(
        detect_composer_trigger("/usr/bin", 4, ComposerSurface::Thread),
        None
    );
}

#[test]
fn slash_menu_and_router_handle_builtins_provider_skills_sidechat_and_botchat() {
    let thread_ctx = base_slash_ctx(ComposerSurface::Thread);
    let all = build_slash_command_menu("", &thread_ctx);
    let labels: Vec<&str> = all.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"/model"));
    assert!(labels.contains(&"/side"));
    assert!(labels.contains(&"/btw"));
    assert!(labels.contains(&"/compact"));
    assert!(labels.contains(&"/goal"));
    assert!(labels.contains(&"/skill:cxc-loop"));
    // Provider `/fork` is deduplicated because GOAT reserves `/fork`
    assert_eq!(labels.iter().filter(|&&l| l == "/fork").count(), 1);

    // `/sk` surfaces all skills
    let sk = build_slash_command_menu("sk", &thread_ctx);
    assert!(sk.iter().any(|i| i.label == "/skill:cxc-loop"));
    assert!(sk.iter().any(|i| i.label == "/skill:goat:deploy"));

    // SideChat gates out `/side`, `/btw`, `/fork`, `/clear` (fixes W5-P0-8!)
    let side_ctx = base_slash_ctx(ComposerSurface::SideChat);
    let side_labels: Vec<String> = build_slash_command_menu("", &side_ctx)
        .into_iter()
        .map(|i| i.label)
        .collect();
    assert!(!side_labels.contains(&"/side".to_owned()));
    assert!(!side_labels.contains(&"/btw".to_owned()));
    assert!(!side_labels.contains(&"/fork".to_owned()));
    assert!(!side_labels.contains(&"/clear".to_owned()));

    // Typed send-intercept router handles `/side`, `/btw`, `/skill:<name>`, and SideChat gating
    assert_eq!(
        route_submitted_slash_command("/side what is this?", &thread_ctx),
        ComposerSlashRoute::OpenSideChat {
            prompt: "what is this?".to_owned()
        }
    );
    assert_eq!(
        route_submitted_slash_command("/btw quick check", &thread_ctx),
        ComposerSlashRoute::OpenSideChat {
            prompt: "quick check".to_owned()
        }
    );
    // Inside SideChat, `/side` is NOT intercepted as nested side chat
    assert_eq!(
        route_submitted_slash_command("/side nested", &side_ctx),
        ComposerSlashRoute::PassThrough {
            text: "/side nested".to_owned()
        }
    );
    assert_eq!(
        route_submitted_slash_command("/skill:cxc-loop run tests", &thread_ctx),
        ComposerSlashRoute::PassThrough {
            text: "$cxc-loop run tests".to_owned()
        }
    );
    assert_eq!(
        route_submitted_slash_command("/clear", &thread_ctx),
        ComposerSlashRoute::ClearSession
    );
    assert_eq!(
        route_submitted_slash_command("/goal ship it", &thread_ctx),
        ComposerSlashRoute::ProviderCommand {
            name: "goal".to_owned(),
            args: "ship it".to_owned(),
            raw_text: "/goal ship it".to_owned(),
        }
    );

    // BotChat excludes coding-only provider commands (`/compact`, `/side`, etc.)
    let bot_ctx = base_slash_ctx(ComposerSurface::BotChat);
    let bot_labels: Vec<String> = build_slash_command_menu("", &bot_ctx)
        .into_iter()
        .map(|i| i.label)
        .collect();
    assert!(bot_labels.contains(&"/clear".to_owned()));
    assert!(bot_labels.contains(&"/model".to_owned()));
    assert!(bot_labels.contains(&"/goal".to_owned()));
    assert!(!bot_labels.contains(&"/compact".to_owned()));
    assert!(!bot_labels.contains(&"/side".to_owned()));
}

#[test]
fn context_serializer_fixes_phone_uri_validates_records_and_roundtrips_envelope() {
    assert_eq!(
        canonical_capability_uri(ComposerCapabilityKind::Phone),
        "goat-context://v1/phone-capability/capability_phone"
    );

    // Draft with Phone + Browser + referenced remote Thread + orphaned App + Bot target
    let draft = "Use [@Phone](capability:phone) and [Browser](goat-context://v1/capability/capability_browser) with [Studio](goat-context://v1/thread/thr_1)";
    let records = vec![
        ComposerContextRecordInput {
            kind: ComposerContextRecordKind::Thread,
            mention_id: "thr_1".to_owned(),
            primary_id: "thread-abc".to_owned(),
            secondary_id: None,
            label: Some("Studio\nPlan".to_owned()),
            secondary_label: None,
            url: None,
            browser_instance_id: None,
            machine_node_id: Some("mac-studio".to_owned()),
            machine_name: Some("Mac Studio".to_owned()),
            bot_id: None,
            bot_name: None,
            always_attach: false,
        },
        ComposerContextRecordInput {
            kind: ComposerContextRecordKind::App,
            mention_id: "orphan_app".to_owned(),
            primary_id: "com.apple.Safari".to_owned(),
            secondary_id: None,
            label: Some("Safari".to_owned()),
            secondary_label: None,
            url: None,
            browser_instance_id: None,
            machine_node_id: None,
            machine_name: None,
            bot_id: None,
            bot_name: None,
            always_attach: false,
        },
        ComposerContextRecordInput {
            kind: ComposerContextRecordKind::Bot,
            mention_id: "bot_target".to_owned(),
            primary_id: "bot_shuffle".to_owned(),
            secondary_id: None,
            label: Some("셔플".to_owned()),
            secondary_label: None,
            url: None,
            browser_instance_id: None,
            machine_node_id: None,
            machine_name: None,
            bot_id: None,
            bot_name: None,
            always_attach: true,
        },
    ];

    // On StartThread: orphan stripped + bot stripped (illegal on StartThread)
    let prepared_start = prepare_composer_message_for_send(
        ComposerSendPath::StartThread,
        draft,
        &records,
        ComposerSendSerializeOptions::default(),
    )
    .unwrap();
    assert_eq!(prepared_start.stripped_record_count, 2);
    assert_eq!(prepared_start.context_record_count, 1);
    assert!(prepared_start.has_remote_thread_context);
    assert_eq!(
        prepared_start.remote_thread_machine_names,
        vec!["Mac Studio"]
    );
    assert_eq!(prepared_start.bot_target_id, None);
    assert_eq!(
        prepared_start.capabilities,
        vec![
            ComposerCapabilityKind::Phone,
            ComposerCapabilityKind::Browser
        ]
    );
    assert!(
        prepared_start
            .text
            .contains("[Capability: Phone; ref=capability_phone]")
    );
    assert!(prepared_start.text.contains("<goat_context version=\"1\">"));
    assert!(
        prepared_start
            .text
            .contains("[Thread: Studio Plan](thread:mac-studio:thread-abc)")
    );

    // Display extraction restores canonical `goat-context://v1/phone-capability/capability_phone`
    let extracted = extract_goat_context_for_display(&prepared_start.text).unwrap();
    assert!(
        extracted
            .text
            .contains("[Phone](goat-context://v1/phone-capability/capability_phone)")
    );
    assert!(
        extracted
            .text
            .contains("[Browser](goat-context://v1/capability/capability_browser)")
    );
    assert!(!extracted.text.contains("<goat_context"));

    // Draft collapse restores editable markdown chips
    let collapsed = collapse_goat_context_for_draft(&prepared_start.text);
    assert!(collapsed.contains("[@Phone](capability:phone)"));
    assert!(collapsed.contains("[@Browser](capability:browser)"));

    // On GoatBotSend: Bot record is preserved and routed
    let prepared_bot = prepare_composer_message_for_send(
        ComposerSendPath::GoatBotSend,
        "Hello",
        &records[2..3],
        ComposerSendSerializeOptions::default(),
    )
    .unwrap();
    assert_eq!(prepared_bot.bot_target_id.as_deref(), Some("bot_shuffle"));
    assert_eq!(prepared_bot.context_record_count, 1);
    assert!(
        prepared_bot
            .context_records_json
            .contains("\"kind\":\"bot\"")
    );

    // Code block chips are NOT expanded
    let code_text = "```\n[@Phone](capability:phone)\n```";
    assert_eq!(expand_capability_chips_for_send(code_text), code_text);
}

#[test]
fn cgate_r1_regressions_p0_p1_p2_all_covered() {
    // [P0-1] Non-ASCII (Korean/CJK/emoji) immediately before `\n\n<goat_context>` and `\n<goat_context>` must never panic!
    let ko_double = "Use [Capability: Phone; ref=capability_phone] 확인\n\n<goat_context version=\"1\">\n<context kind=\"capability\" id=\"capability_phone\">\ncapability: phone\n</context>\n</goat_context>";
    let extracted_ko = extract_goat_context_for_display(ko_double).unwrap();
    assert_eq!(
        extracted_ko.text,
        "Use [Phone](goat-context://v1/phone-capability/capability_phone) 확인"
    );
    let ko_single = "한 [Capability: Phone; ref=capability_phone]\n<goat_context version=\"1\">\n<context kind=\"capability\" id=\"capability_phone\">\ncapability: phone\n</context>\n</goat_context>";
    let extracted_ko_single = extract_goat_context_for_display(ko_single).unwrap();
    assert_eq!(
        extracted_ko_single.text,
        "한 [Phone](goat-context://v1/phone-capability/capability_phone)"
    );

    // [P1-1] Promoted threads (`kind == "promotion"`) stay Root and never fold
    let mut promo = base_class_input("t-promo");
    promo.launched_by_kind = Some("promotion".to_owned());
    promo.launched_by_thread_id = Some("t-root".to_owned());
    let promo_cls = classify_thread_child(&promo);
    assert_eq!(promo_cls.kind, ThreadChildKind::Root);
    assert!(!promo_cls.folds_under_launcher_row);

    // [P1-2] delegate_task without environmentId is NOT remote-delegated and does NOT fold
    let mut local_del = base_class_input("t-ldel");
    local_del.launched_by_kind = Some("launch".to_owned());
    local_del.launched_by_via = Some("delegate_task".to_owned());
    local_del.launched_by_thread_id = Some("t-root".to_owned());
    let ldel_cls = classify_thread_child(&local_del);
    assert_eq!(ldel_cls.kind, ThreadChildKind::Subagent);
    assert!(!ldel_cls.is_remote_delegated);
    assert!(!ldel_cls.folds_under_launcher_row);

    // [P1-3] Canonical /mcp aliases, goat_call {resource, verb, arguments}, and OpenCode 2 prefix
    let targets = collect_turn_thread_targets(&[
        TurnThreadItemInput {
            run_id: Some("r-mcp".to_owned()),
            item_id: "i1".to_owned(),
            item_type: "dynamic_tool".to_owned(),
            status: Some("completed".to_owned()),
            tool_name: Some("mcp__goat-direct__goat_task_create".to_owned()),
            input_json: Some(r#"{"title":"Direct Task"}"#.to_owned()),
            output_json: Some(r#"{"threadId":"t-1"}"#.to_owned()),
            output_omitted: false,
            target_thread_id: None,
            title: None,
            ..Default::default()
        },
        TurnThreadItemInput {
            run_id: Some("r-mcp".to_owned()),
            item_id: "i2".to_owned(),
            item_type: "dynamic_tool".to_owned(),
            status: Some("completed".to_owned()),
            tool_name: Some("goat-thr123_goat_thread_create_many".to_owned()),
            input_json: None,
            output_json: Some(r#"{"threads":[{"threadId":"t-2"},{"threadId":"t-3"}]}"#.to_owned()),
            output_omitted: false,
            target_thread_id: None,
            title: None,
            ..Default::default()
        },
        TurnThreadItemInput {
            run_id: Some("r-mcp".to_owned()),
            item_id: "i3".to_owned(),
            item_type: "dynamic_tool".to_owned(),
            status: Some("completed".to_owned()),
            tool_name: Some("goat.call".to_owned()),
            input_json: Some(
                r#"{"resource":"thread","verb":"launch","arguments":{"title":"RV"}}"#.to_owned(),
            ),
            output_json: Some(r#"{"threadId":"t-4"}"#.to_owned()),
            output_omitted: false,
            target_thread_id: None,
            title: None,
            ..Default::default()
        },
    ]);
    assert_eq!(targets.len(), 4);
    assert!(targets[0].is_subagent);
    assert_eq!(targets[3].title.as_deref(), Some("RV"));

    // [P1-4] SideChat blocks provider /clear, /fork, /side, /btw; non-compactable blocks /compact
    let mut side_ctx = base_slash_ctx(ComposerSurface::SideChat);
    side_ctx.provider_commands.push(ProviderSlashCommandInput {
        name: "clear".to_owned(),
        description: "Provider clear".to_owned(),
    });
    side_ctx.has_compactable_conversation = false;
    let side_menu: Vec<String> = build_slash_command_menu("", &side_ctx)
        .into_iter()
        .map(|i| i.label)
        .collect();
    assert!(!side_menu.contains(&"/clear".to_owned()));
    assert!(!side_menu.contains(&"/fork".to_owned()));
    assert!(!side_menu.contains(&"/compact".to_owned()));
    assert_eq!(
        route_submitted_slash_command("/clear", &side_ctx),
        ComposerSlashRoute::PassThrough {
            text: "/clear".to_owned()
        }
    );
    assert_eq!(
        route_submitted_slash_command("/compact", &side_ctx),
        ComposerSlashRoute::PassThrough {
            text: "/compact".to_owned()
        }
    );
    // `/usage` does not hijack provider commands; only `/usage-limits` opens usage limits
    let thread_ctx = base_slash_ctx(ComposerSurface::Thread);
    assert_eq!(
        route_submitted_slash_command("/usage", &thread_ctx),
        ComposerSlashRoute::PassThrough {
            text: "/usage".to_owned()
        }
    );
    assert_eq!(
        route_submitted_slash_command("/usage-limits", &thread_ctx),
        ComposerSlashRoute::OpenUsageLimits
    );

    // [P1-5] Bot record is stripped on coding-thread SendInput (only allowed on GoatBotSend)
    let bot_rec = ComposerContextRecordInput {
        kind: ComposerContextRecordKind::Bot,
        mention_id: "b1".to_owned(),
        primary_id: "bot_1".to_owned(),
        secondary_id: None,
        label: Some("Bot".to_owned()),
        secondary_label: None,
        url: None,
        browser_instance_id: None,
        machine_node_id: None,
        machine_name: None,
        bot_id: None,
        bot_name: None,
        always_attach: true,
    };
    let send_in = prepare_composer_message_for_send(
        ComposerSendPath::SendInput,
        "hello",
        std::slice::from_ref(&bot_rec),
        ComposerSendSerializeOptions::default(),
    )
    .unwrap();
    assert_eq!(send_in.context_record_count, 0);
    assert_eq!(send_in.stripped_record_count, 1);
    assert_eq!(send_in.bot_target_id, None);

    // [P2-1..P2-3] host_child_running lifts active subagent; manual organizedParent rejects cross-machine; unseen excludes subagents
    let root = base_fold_node("r", "local", 100);
    let mut sub_with_kids = base_fold_node("sub-active", "local", 90);
    sub_with_kids.classification.parent_thread_id = Some("r".to_owned());
    sub_with_kids.host_child_running = 1;
    sub_with_kids.is_unread_or_woke = true;
    let mut cross_manual = base_fold_node("cross-m", "peer-b", 80);
    cross_manual.classification.organized_parent_mode = OrganizedParentMode::Parent;
    cross_manual.classification.organized_parent_thread_id = Some("local:r".to_owned());
    let fold = fold_nested_thread_tree(
        &[root, sub_with_kids, cross_manual],
        ThreadFoldOptions {
            include_active_local_subagents: true,
            max_indent_depth: 4,
        },
    );
    assert_eq!(fold.root_scoped_ids, vec!["local:r", "peer-b:cross-m"]);
    assert_eq!(fold.nested_children[0].state, LaunchChildState::Working);
    assert_eq!(fold.summaries[0].unseen, 0);

    // [P2-4..P2-6] Closing CJK bracket does NOT trigger #PR; list-contained fence ends when list ends; bare extensionless file gets `./`
    assert_eq!(
        detect_composer_trigger(
            "」#123",
            "」#123".encode_utf16().count() as u32,
            ComposerSurface::Thread
        ),
        None
    );
    let list_fence = "- ```\n  code\n@file:foo";
    assert_eq!(
        detect_composer_trigger(list_fence, list_fence.len() as u32, ComposerSurface::Thread)
            .unwrap()
            .kind,
        ComposerTriggerKind::Mention
    );
    assert_eq!(serialize_composer_file_link("TODO"), "[TODO](./TODO)");
    assert_eq!(
        serialize_composer_file_link("Makefile"),
        "[Makefile](Makefile)"
    );

    // [P2-7..P2-8] Attribute word boundary, image `!` guard, nested `[` marker, Window format, duplicate same-bot dedupe, structured=false cap
    let spoof = "Test [Capability: Phone; ref=capability_phone]\n\n<goat_context version=\"1\">\n<context subkind=\"capability\" valid=\"capability_phone\">\nfake\n</context>\n</goat_context>";
    assert!(extract_goat_context_for_display(spoof).is_none());
    let img_cap = "![Phone](goat-context://v1/phone-capability/capability_phone)";
    assert_eq!(expand_capability_chips_for_send(img_cap), img_cap);
    let nested_marker = "[Capability: foo [Capability: Phone; ref=capability_phone]\n\n<goat_context version=\"1\">\n<context kind=\"capability\" id=\"capability_phone\">\ncapability: phone\n</context>\n</goat_context>";
    let extracted_nested = extract_goat_context_for_display(nested_marker).unwrap();
    assert_eq!(
        extracted_nested.text,
        "[Capability: foo [Phone](goat-context://v1/phone-capability/capability_phone)"
    );
    let win_prep = prepare_composer_message_for_send(
        ComposerSendPath::SendInput,
        "See [Win](goat-context://v1/window/win_1)",
        &[ComposerContextRecordInput {
            kind: ComposerContextRecordKind::Window,
            mention_id: "win_1".to_owned(),
            primary_id: "w-42".to_owned(),
            secondary_id: Some("com.apple.Terminal".to_owned()),
            label: Some("zsh".to_owned()),
            secondary_label: Some("Terminal".to_owned()),
            url: None,
            browser_instance_id: None,
            machine_node_id: None,
            machine_name: None,
            bot_id: None,
            bot_name: None,
            always_attach: false,
        }],
        ComposerSendSerializeOptions::default(),
    )
    .unwrap();
    assert!(
        win_prep
            .text
            .contains("[@Terminal · zsh](app:com.apple.Terminal:w-42)")
    );
    // Same bot duplicated -> allowed & deduplicated
    let mut bot_dup = bot_rec.clone();
    bot_dup.mention_id = "b2".to_owned();
    let dedup_bot = prepare_composer_message_for_send(
        ComposerSendPath::GoatBotSend,
        "hi",
        &[bot_rec, bot_dup],
        ComposerSendSerializeOptions::default(),
    )
    .unwrap();
    assert_eq!(dedup_bot.context_record_count, 1);
    assert_eq!(dedup_bot.bot_target_id.as_deref(), Some("bot_1"));

    // [C-Gate R2 P2-1] OpenCode 2 dynamic prefix with underscores inside `<threadId>`
    let underscored = collect_turn_thread_targets(&[TurnThreadItemInput {
        run_id: Some("r-oc2".to_owned()),
        item_id: "i-oc2".to_owned(),
        item_type: "dynamic_tool".to_owned(),
        status: Some("completed".to_owned()),
        tool_name: Some("goat-thr_sub_123_goat_task_create".to_owned()),
        input_json: Some(r#"{"title":"Underscore ID"}"#.to_owned()),
        output_json: Some(r#"{"threadId":"t-oc2"}"#.to_owned()),
        output_omitted: false,
        target_thread_id: None,
        title: None,
        ..Default::default()
    }]);
    assert_eq!(underscored.len(), 1);
    assert_eq!(underscored[0].thread_id, "t-oc2");
    assert!(underscored[0].is_subagent);

    // [C-Gate R2 P2-2] NewTask (`has_thread == false`) hides /side, /btw, /fork, /clear in menu
    let mut new_task_ctx = base_slash_ctx(ComposerSurface::NewTask);
    new_task_ctx.has_thread = false;
    let nt_labels: Vec<String> = build_slash_command_menu("", &new_task_ctx)
        .into_iter()
        .map(|i| i.label)
        .collect();
    assert!(!nt_labels.contains(&"/side".to_owned()));
    assert!(!nt_labels.contains(&"/btw".to_owned()));
    assert!(!nt_labels.contains(&"/fork".to_owned()));
    assert!(!nt_labels.contains(&"/clear".to_owned()));
}
