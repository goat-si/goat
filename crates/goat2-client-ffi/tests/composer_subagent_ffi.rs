//! Integration tests for Wave 20-R R-20C + R-20D UniFFI facade (`composer_subagent_ffi`).

use goat2_client_ffi::composer_subagent_ffi::*;

fn structured_options() -> FfiComposerSendSerializeOptions {
    FfiComposerSendSerializeOptions {
        structured_records: true,
        keep_thread_links: false,
        target_environment_id: None,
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
