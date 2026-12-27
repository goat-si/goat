//! Comprehensive Red-first -> Green unit and contract tests for `domains::conversation_find`.

use std::collections::BTreeMap;

use goat2_contracts::ClientFrame;

use super::*;

#[test]
fn iso8601_parses_fractional_and_standard_and_rejects_invalid() {
    // Standard Z
    assert_eq!(parse_iso8601_timestamp_ms("1970-01-01T00:00:00Z"), Some(0));
    // Fractional 3 digits (BS-2 regression case)
    assert_eq!(
        parse_iso8601_timestamp_ms("2026-12-20T12:34:56.789Z"),
        Some(1_797_770_096_789)
    );
    // Fractional 1 digit and 6 digits
    assert_eq!(
        parse_iso8601_timestamp_ms("1970-01-01T00:00:01.5Z"),
        Some(1_500)
    );
    assert_eq!(
        parse_iso8601_timestamp_ms("1970-01-01T00:00:01.050999Z"),
        Some(1_050)
    );
    // Timezone offsets (+09:00 and -05:30)
    assert_eq!(
        parse_iso8601_timestamp_ms("1970-01-01T09:00:00.25+09:00"),
        Some(250)
    );
    assert_eq!(
        parse_iso8601_timestamp_ms("1969-12-31T18:30:00-05:30"),
        Some(0)
    );
    // Leap day valid vs invalid
    assert!(parse_iso8601_timestamp_ms("2024-02-29T00:00:00Z").is_some());
    assert!(parse_iso8601_timestamp_ms("2023-02-29T00:00:00Z").is_none());
    assert!(parse_iso8601_timestamp_ms("2026-13-01T00:00:00Z").is_none());
    assert!(parse_iso8601_timestamp_ms("2026-12-20T12:34:56.Z").is_none());
    assert!(parse_iso8601_timestamp_ms("not-a-date").is_none());
    // Round-trip format
    assert_eq!(
        format_iso8601_utc_ms(1_797_770_096_789).as_deref(),
        Some("2026-12-20T12:34:56.789Z")
    );
}

#[test]
fn plain_text_and_utf16_highlights_handle_markdown_unicode_and_surrogates() {
    let md = "```ts\nconst x = 1;\n```\n## Heading\n> **Don’t** miss [GOAT docs](https://example.com) ![img](https://a/b.png) 🚀 İstanbul ς!";
    let plain = plain_find_text(md);
    assert!(!plain.contains("```"));
    assert!(plain.contains("const x = 1;"));
    assert!(!plain.contains("https://example.com"));
    assert!(!plain.contains("https://a/b.png"));
    assert!(plain.contains("Heading"));
    assert!(plain.contains("Don’t"));
    assert!(plain.contains("GOAT docs"));

    // Straight apostrophe finds curly apostrophe
    let spans = find_utf16_highlight_spans(&plain, "don't");
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].length_utf16, 5);

    // Astral emoji (2 UTF-16 units) shifts UTF-16 offset by +2, Turkish İ folds to 'i' without shifting offset
    let sample = "🚀 İstanbul ς";
    let istanbul_spans = find_utf16_highlight_spans(sample, "istanbul");
    assert_eq!(istanbul_spans.len(), 1);
    assert_eq!(istanbul_spans[0].start_utf16, 3); // 🚀 (2) + ' ' (1)
    assert_eq!(istanbul_spans[0].length_utf16, 8);

    // Greek final sigma ς matches σ
    let sigma_spans = find_utf16_highlight_spans(sample, "σ");
    assert_eq!(sigma_spans.len(), 1);
    assert_eq!(sigma_spans[0].start_utf16, 12);

    // Snippet extraction clips safely around UTF-16 boundaries and carries highlights
    let long = format!("{} needle {}", "a".repeat(50), "b".repeat(50));
    let snippet = extract_snippet_with_highlights(&long, "needle", 10);
    assert!(snippet.clipped_start);
    assert!(snippet.clipped_end);
    assert_eq!(snippet.highlights.len(), 1);
    let h = snippet.highlights[0];
    let utf16: Vec<u16> = snippet.text.encode_utf16().collect();
    let matched = String::from_utf16(&utf16[h.start_utf16 as usize..h.end_utf16 as usize])
        .expect("valid utf16 slice");
    assert_eq!(matched, "needle");

    // Surrogate-safe UTF-16 clamping never splits 🚀
    let clamped = clamp_utf16_safely("ab🚀cd", 3);
    assert_eq!(clamped, "ab");
    assert_eq!(clamp_utf16_safely("ab🚀cd", 4), "ab🚀");
}

#[test]
fn closed_schema_find_in_thread_and_history_search_validate_against_client_frame() {
    // 1. Local find_in_thread omits machine and validates against ClientFrame::FindInThread
    let local_find = build_find_in_thread_frame(&FindInThreadRequestInput {
        req_id: "req-find-1".into(),
        thread_id: "env-hub::thr-local".into(),
        query: "  deploy  ".into(),
        machine: None,
        include_inherited: Some(true),
    })
    .expect("local find_in_thread builds");
    assert!(local_find.get("machine").is_none());
    assert!(local_find.get("clientRequestId").is_none());
    let parsed_local: ClientFrame =
        serde_json::from_value(local_find).expect("valid ClientFrame::FindInThread");
    match parsed_local {
        ClientFrame::FindInThread {
            req_id,
            thread_id,
            machine,
            query,
            include_inherited,
        } => {
            assert_eq!(req_id, "req-find-1");
            assert_eq!(thread_id.as_str(), "thr-local");
            assert!(machine.is_none());
            assert_eq!(query, "deploy");
            assert_eq!(include_inherited, Some(true));
        }
        other => panic!("unexpected frame: {other:?}"),
    }

    // 2. Remote goat2-remote: thread attaches closed MachineRef and strips composite prefix
    let remote_find = build_find_in_thread_frame(&FindInThreadRequestInput {
        req_id: "req-find-2".into(),
        thread_id: "goat2-remote:node-remote-1:thr-99".into(),
        query: "deploy".into(),
        machine: Some(WireMachineRefInput {
            node_id: "node-remote-1".into(),
            name: "Remote Box".into(),
        }),
        include_inherited: None,
    })
    .expect("remote find_in_thread builds");
    assert!(remote_find.get("includeInherited").is_none());
    let parsed_remote: ClientFrame =
        serde_json::from_value(remote_find).expect("valid remote ClientFrame::FindInThread");
    match parsed_remote {
        ClientFrame::FindInThread {
            thread_id, machine, ..
        } => {
            assert_eq!(thread_id.as_str(), "thr-99");
            let m = machine.expect("machine ref present");
            assert_eq!(m.node_id, "node-remote-1");
            assert_eq!(m.name, "Remote Box");
        }
        other => panic!("unexpected frame: {other:?}"),
    }

    // 3. Closed-schema search_threads (thread scope & all scope) validate against ClientFrame::SearchThreads
    let history_thread = build_history_search_frame(&HistorySearchRequestInput {
        req_id: "req-hist-1".into(),
        client_request_id: "creq-hist-1".into(),
        query: "  needle  ".into(),
        scope: Some(HistorySearchScope::Thread),
        thread_id: Some("thr-1".into()),
        project_ids: None,
        include_archived: None,
        titles_only: None,
        kinds: None,
        exclude_side_chats: None,
        limit: None,
        offset: None,
        hosts: None,
        since: None,
        until: None,
        roles: None,
        hits_per_thread: None,
        context_messages: None,
    })
    .expect("thread scope history search builds");
    let parsed_hist: ClientFrame =
        serde_json::from_value(history_thread).expect("valid ClientFrame::SearchThreads");
    match parsed_hist {
        ClientFrame::SearchThreads {
            req_id,
            client_request_id,
            query,
            limit,
            hits_per_thread,
            context_messages,
            ..
        } => {
            assert_eq!(req_id, "req-hist-1");
            assert_eq!(client_request_id, "creq-hist-1");
            assert_eq!(query.0.as_str(), "needle");
            assert_eq!(limit, Some(30));
            assert_eq!(hits_per_thread, Some(5));
            assert_eq!(context_messages, Some(1));
        }
        other => panic!("unexpected frame: {other:?}"),
    }

    // 4. Remote thread rejected for thread/subtree scope (W4-1 invariant)
    let bad_remote_scope = build_history_search_frame(&HistorySearchRequestInput {
        req_id: "req-hist-bad".into(),
        client_request_id: "creq-hist-bad".into(),
        query: "needle".into(),
        scope: Some(HistorySearchScope::Subtree),
        thread_id: Some("goat2-remote:node-1:thr-99".into()),
        project_ids: None,
        include_archived: None,
        titles_only: None,
        kinds: None,
        exclude_side_chats: None,
        limit: None,
        offset: None,
        hosts: None,
        since: None,
        until: None,
        roles: None,
        hits_per_thread: None,
        context_messages: None,
    });
    assert!(bad_remote_scope.is_err());
}

#[test]
fn history_search_projection_preserves_bs2_owned_agent_waiting_and_fractional_timestamps() {
    let raw = r#"{
      "searchThreads": {
        "matches": [
          {
            "threadId": "thr-user-1",
            "host": "env-hub",
            "hostName": "Studio Hub",
            "title": "Human chat",
            "snippet": "needle in user thread",
            "source": "user",
            "kind": "user",
            "status": "waiting",
            "updatedAt": "2026-12-20T12:34:56.789Z",
            "messageCreatedAt": "2026-12-20T12:34:56.789Z",
            "archived": false
          },
          {
            "threadId": "thr-bot-1",
            "host": "env-hub",
            "hostName": "Studio Hub",
            "title": "Bot chat",
            "snippet": "needle in bot thread",
            "source": "assistant",
            "kind": "bot",
            "status": "working",
            "updatedAt": "2026-12-20T12:10:00Z",
            "archived": false
          },
          {
            "threadId": "thr-worker-1",
            "host": "env-hub",
            "hostName": "Studio Hub",
            "title": "Worker subagent",
            "snippet": "needle in worker",
            "source": "assistant",
            "kind": "worker",
            "status": "running",
            "updatedAt": "2026-12-20T12:00:00Z",
            "archived": false
          }
        ],
        "total": 3,
        "hasMore": false,
        "truncated": false,
        "indexComplete": true
      }
    }"#;

    let owned = parse_history_search_response(
        raw,
        &HistorySearchProjectionFilter {
            owned_agents_only: true,
            waiting_only: false,
            include_archived: false,
            machine_id: None,
            project_id: None,
            default_machine_id: None,
            highlight_query: Some("needle".into()),
        },
    )
    .expect("parses owned agent projection");
    assert_eq!(owned.hits.len(), 2);
    assert_eq!(owned.hits[0].title, "Human chat");
    assert_eq!(owned.hits[1].title, "Bot chat");
    assert!(owned.hits[0].is_owned_agent);
    assert_eq!(owned.hits[0].status, HistorySearchThreadStatus::Waiting);
    assert_eq!(owned.hits[0].updated_at_ms, Some(1_797_770_096_789));
    assert_eq!(owned.hits[0].snippet_highlights.len(), 1);
    assert_eq!(owned.hits[0].snippet_highlights[0].start_utf16, 0);
    assert_eq!(owned.hits[0].snippet_highlights[0].length_utf16, 6);
    assert!(owned.filtered_locally);
    assert_eq!(owned.total_count, 2);

    let waiting = parse_history_search_response(
        raw,
        &HistorySearchProjectionFilter {
            owned_agents_only: true,
            waiting_only: true,
            ..Default::default()
        },
    )
    .expect("parses waiting projection");
    assert_eq!(waiting.hits.len(), 1);
    assert_eq!(waiting.hits[0].raw_thread_id, "thr-user-1");
}

#[test]
fn engine_fences_stale_generations_and_preserves_history_jump_anchor() {
    let mut engine = ConversationFindEngine::new();
    let req1 = HistorySearchRequestInput {
        req_id: "req-1".into(),
        client_request_id: "creq-1".into(),
        query: "alpha".into(),
        scope: Some(HistorySearchScope::All),
        thread_id: None,
        project_ids: None,
        include_archived: None,
        titles_only: None,
        kinds: None,
        exclude_side_chats: None,
        limit: None,
        offset: None,
        hosts: None,
        since: None,
        until: None,
        roles: None,
        hits_per_thread: None,
        context_messages: None,
    };
    let t1 = engine.begin_history_search(&req1, false).expect("ticket 1");
    assert!(t1.should_dispatch);
    assert_eq!(t1.debounce_ms, HISTORY_DEBOUNCE_MS);

    let mut req2 = req1.clone();
    req2.req_id = "req-2".into();
    req2.client_request_id = "creq-2".into();
    req2.query = "beta".into();
    let t2 = engine.begin_history_search(&req2, true).expect("ticket 2");
    assert!(t2.should_dispatch);
    assert_eq!(t2.debounce_ms, 0);
    assert!(t2.generation > t1.generation);

    let stale_payload = r#"{"searchThreads":{"matches":[],"total":0,"hasMore":false,"truncated":false,"indexComplete":true}}"#;
    let outcome = engine
        .apply_history_search_response(t1.generation, stale_payload, &Default::default())
        .expect("stale ignored without error");
    assert!(matches!(
        outcome,
        HistorySearchApplyOutcome::StaleIgnored { .. }
    ));
    assert_eq!(
        engine.history_state().status,
        HistorySearchStatus::Searching
    );

    // Cancelled error on current generation resets to Idle, not Failed (BS-2 fix)
    let cancel_outcome = engine.apply_history_search_error(t2.generation, "cancelled".into(), true);
    assert!(matches!(
        cancel_outcome,
        HistorySearchApplyOutcome::FailedApplied {
            cancelled: true,
            ..
        }
    ));
    assert_eq!(engine.history_state().status, HistorySearchStatus::Idle);

    // In-thread find preserves pending start_entry_id until that entry arrives
    let snap = engine.open_find(
        "env::thr-1".into(),
        Some("needle".into()),
        Some("m-old".into()),
    );
    assert!(snap.is_open);
    let snap2 = engine.update_find_entries(vec![ConversationFindEntry {
        id: "m-new".into(),
        text: "needle newest".into(),
    }]);
    assert_eq!(snap2.pending_start_entry_id.as_deref(), Some("m-old"));
    assert_eq!(snap2.active_index, 0);
    // Once m-old arrives, active_index jumps to m-old (index 0) and clears pending_start_entry_id
    let snap3 = engine.update_find_entries(vec![
        ConversationFindEntry {
            id: "m-old".into(),
            text: "needle older".into(),
        },
        ConversationFindEntry {
            id: "m-new".into(),
            text: "needle newest".into(),
        },
    ]);
    assert_eq!(snap3.active_index, 0);
    assert_eq!(snap3.matches[0].entry_id, "m-old");
    assert!(snap3.pending_start_entry_id.is_none());
}

#[test]
fn new_task_normalizer_resolves_sticky_fallback_effort_and_send_gate() {
    let ctx = NewTaskProjectModelContext {
        providers: vec![NewTaskProviderInput {
            instance_id: "claude-1".into(),
            driver: "claudeAgent".into(),
            display_name: None,
            enabled: true,
            project_enabled_override: None,
            installed: true,
            auth_status: Some("authenticated".into()),
            availability: Some("available".into()),
            continuation_group_key: None,
            hidden_models: vec!["legacy-hidden".into()],
            model_order: vec!["sonnet".into(), "opus".into()],
            update_required_models: vec![],
            models: vec![
                ModelCatalogEntryInput {
                    slug: "opus".into(),
                    name: "Claude Opus".into(),
                    sub_provider: None,
                    is_default: false,
                    is_legacy: false,
                    is_custom: false,
                    capabilities: Some(ModelCapabilitiesInput {
                        supports_reasoning_effort: true,
                        supported_efforts: vec!["low".into(), "medium".into(), "high".into()],
                        default_effort: Some("high".into()),
                        option_descriptors: None,
                    }),
                },
                ModelCatalogEntryInput {
                    slug: "sonnet".into(),
                    name: "Claude Sonnet".into(),
                    sub_provider: None,
                    is_default: true,
                    is_legacy: false,
                    is_custom: false,
                    capabilities: Some(ModelCapabilitiesInput {
                        supports_reasoning_effort: true,
                        supported_efforts: vec!["low".into(), "medium".into()],
                        default_effort: Some("medium".into()),
                        option_descriptors: None,
                    }),
                },
                ModelCatalogEntryInput {
                    slug: "legacy-hidden".into(),
                    name: "Legacy".into(),
                    sub_provider: None,
                    is_default: false,
                    is_legacy: true,
                    is_custom: false,
                    capabilities: None,
                },
            ],
        }],
        locked_provider_instance_id: None,
        include_hidden: false,
        draft_selection: None,
        project_default_selection: None,
        sticky_selection: Some(NormalizedModelSelection {
            instance_id: "claude-1".into(),
            model: "opus".into(),
            model_label: None,
            effort: Some("unsupported-max".into()),
            options: vec![
                ProviderOptionSelection {
                    id: "persistenceMode".into(),
                    value: NewTaskOptionValue::String("strict".into()),
                },
                ProviderOptionSelection {
                    id: "fastMode".into(),
                    value: NewTaskOptionValue::Bool(true),
                },
            ],
        }),
        catalog_loaded: true,
    };

    let normalized = normalize_new_task_draft(&NewTaskDraftNormalizeInput {
        draft_id: "draft-1".into(),
        text: "  Build MIG-14  ".into(),
        attachment_ids: vec![],
        revision: 2,
        pending_submission: None,
        model_context: ctx,
    });
    assert_eq!(normalized.options.len(), 2);
    // model_order places sonnet before opus deterministically
    assert_eq!(normalized.options[0].selection.model, "sonnet");
    assert_eq!(normalized.options[1].selection.model, "opus");
    assert_eq!(normalized.options[0].provider_label, "Claude");
    // Sticky selection wins, strips persistenceMode, and normalizes unsupported effort to default "high"
    let sel = normalized
        .effective_selection
        .expect("sticky selection resolved");
    assert_eq!(sel.model, "opus");
    assert_eq!(sel.effort.as_deref(), Some("high"));
    assert!(sel.options.iter().all(|o| o.id != "persistenceMode"));
    assert!(normalized.unavailable_reason.is_none());

    // Worktree without branch blocks send
    let gate = resolve_new_task_send_gate(&NewTaskSendGateInput {
        draft_id: "draft-1".into(),
        has_project: true,
        text: "Build MIG-14".into(),
        attachment_count: 0,
        failed_attachment_count: 0,
        pending_fleet_attachment_count: 0,
        is_fleet_draft: false,
        is_clone_blocking: false,
        is_submitting: false,
        is_voice_recording: false,
        is_checking_out: false,
        hydration_failed: false,
        is_environment_connected: true,
        can_operate: true,
        workspace_mode: NewTaskWorkspaceMode::Worktree,
        branch: None,
        is_git_repository: true,
        has_effective_selection: true,
        unavailable_reason: None,
        child_kind: AgentChildKind::None,
        fleet_machine_label: None,
        fleet_machine_selectable: None,
    });
    assert!(!gate.allowed);
    assert_eq!(
        gate.block_reason.as_deref(),
        Some("Choose a base branch before creating a worktree.")
    );
}

#[test]
fn agent_awareness_projects_roster_badge_and_background_work_rollup() {
    let runs = vec![
        AgentRunInput {
            id: "run-rolled".into(),
            status: AgentRunStatus::RolledBack,
            ordinal: 1,
            started_at_ms: Some(1_000),
        },
        AgentRunInput {
            id: "run-2".into(),
            status: AgentRunStatus::Running,
            ordinal: 2,
            started_at_ms: Some(2_000),
        },
    ];
    let agents = vec![
        AgentSnapshotInput {
            id: "ag-rolled".into(),
            thread_id: "thr-1".into(),
            run_id: Some("run-rolled".into()),
            title: Some("Rolled".into()),
            prompt: "ignored".into(),
            status: AgentStatus::Running,
            progress: None,
            result: None,
            child_thread_id: None,
            remote_host: None,
            remote_thread_id: None,
            workflow_name: None,
            is_workflow: false,
            origin: AgentOrigin::AppOwned,
            driver: None,
            native_task_id: None,
            native_ref_strong: false,
            started_at_ms: Some(1_000),
            completed_at_ms: None,
            updated_at_ms: 1_500,
            child_kind: None,
        },
        AgentSnapshotInput {
            id: "ag-1".into(),
            thread_id: "thr-1".into(),
            run_id: Some("run-2".into()),
            title: Some("Subagent: /root/lanes/rust_reviewer/".into()),
            prompt: "Review diff".into(),
            status: AgentStatus::Running,
            progress: Some("Inspecting wire schemas".into()),
            result: None,
            child_thread_id: Some("thr-child-1".into()),
            remote_host: None,
            remote_thread_id: None,
            workflow_name: None,
            is_workflow: false,
            origin: AgentOrigin::AppOwned,
            driver: None,
            native_task_id: None,
            native_ref_strong: false,
            started_at_ms: Some(2_000),
            completed_at_ms: None,
            updated_at_ms: 2_500,
            child_kind: None,
        },
        AgentSnapshotInput {
            id: "ag-2".into(),
            thread_id: "thr-1".into(),
            run_id: Some("run-2".into()),
            title: None,
            prompt: "Check tests".into(),
            status: AgentStatus::Completed,
            progress: None,
            result: Some("All green".into()),
            child_thread_id: None,
            remote_host: Some("mac-mini".into()),
            remote_thread_id: Some("thr-r2".into()),
            workflow_name: None,
            is_workflow: false,
            origin: AgentOrigin::ProviderNative,
            driver: Some("claudeAgent".into()),
            native_task_id: None,
            native_ref_strong: false,
            started_at_ms: Some(2_100),
            completed_at_ms: Some(4_600),
            updated_at_ms: 4_600,
            child_kind: None,
        },
    ];
    let mut host_envs = BTreeMap::new();
    host_envs.insert("mac-mini".into(), "env-mini".into());

    let bg_items = vec![
        BackgroundWorkItemInput {
            task_id: "cmd-1".into(),
            kind: BackgroundWorkKind::Command,
            label: "cargo test".into(),
            description: None,
            child_thread_id: Some("ignored-non-subagent".into()),
            waiting: false,
            child_kind: None,
        },
        BackgroundWorkItemInput {
            task_id: "sub-1".into(),
            kind: BackgroundWorkKind::Subagent,
            label: "Rust Reviewer".into(),
            description: None,
            child_thread_id: Some("thr-child-1".into()),
            waiting: false,
            child_kind: None,
        },
        serde_json::from_value(serde_json::json!({"taskId": "wf-1", "kind": "workflow",
            "label": "review", "waiting": false}))
        .expect("a workflow is a kind of its own"),
    ];
    let pr_watches = vec![BackgroundWorkPrWatchInput {
        host: "GitHub.com".into(),
        repository: "goat-si/GOAT".into(),
        number: 42,
        automatic: false,
        dismissed: false,
        closed_or_merged: false,
        checks_pending: true,
        review_required: false,
    }];

    let rollup = project_agent_awareness_rollup(
        "env-hub",
        &runs,
        &agents,
        &host_envs,
        &bg_items,
        &pr_watches,
        false,
        5_000,
    );
    let roster = rollup.roster.expect("roster present");
    assert_eq!(roster.agents.len(), 2);
    assert_eq!(roster.live_count, 1);
    assert_eq!(roster.settled_count, 1);

    let pill = rollup.pill.expect("pill present");
    assert_eq!(pill.label, "1/2");
    assert_eq!(pill.accessibility_label, "1 of 2 agents working");

    assert_eq!(rollup.sheet_rows[0].model.title, "Rust Reviewer");
    assert_eq!(rollup.sheet_rows[0].elapsed_label.as_deref(), Some("3.0s"));
    assert!(rollup.sheet_rows[0].stop.is_some());
    assert_eq!(
        rollup.sheet_rows[1].open_target,
        Some(AgentOpenTarget {
            environment_id: "env-mini".into(),
            thread_id: "thr-r2".into(),
        })
    );

    let bg = rollup.background_work.expect("background work rollup");
    assert!(bg.waiting);
    assert_eq!(bg.total_count, 4);
    // Ordered: subagent -> command -> monitor (PR watch) -> workflow
    assert_eq!(bg.rows[0].kind, BackgroundWorkKind::Subagent);
    assert_eq!(bg.rows[0].child_thread_id.as_deref(), Some("thr-child-1"));
    assert_eq!(bg.rows[1].kind, BackgroundWorkKind::Command);
    assert!(bg.rows[1].child_thread_id.is_none());
    assert_eq!(bg.rows[2].kind, BackgroundWorkKind::Monitor);
    assert_eq!(bg.rows[2].symbol, "eye");
    assert_eq!(bg.rows[3].kind, BackgroundWorkKind::Workflow);
    assert_eq!(
        bg.title,
        "Waiting on 1 subagent, 1 command, 1 monitor and 1 workflow"
    );
    assert_eq!(bg.capsule_label, "Waiting · Rust Reviewer +3");
}
