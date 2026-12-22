//! Extended edge-case, negative-validation, C-Gate regression, and contract-parity tests.

use std::collections::BTreeMap;

use goat2_contracts::ClientFrame;

use super::*;

#[test]
fn find_in_thread_rejects_conflated_pen_node_id_and_fences_stale_generations() {
    let mut engine = ConversationFindEngine::new();
    let pen_id = "abcdefghijklmnopqrstuvwxyz";
    let err = engine.begin_find_in_thread(&FindInThreadRequestInput {
        req_id: "rf-bad".into(),
        thread_id: "thr-1".into(),
        query: "deploy".into(),
        machine: Some(WireMachineRefInput {
            node_id: pen_id.into(),
            name: "Bad Pen ID".into(),
        }),
        include_inherited: None,
    });
    assert!(
        matches!(err, Err(ConversationFindError::InvalidInput { field, .. }) if field == "machine.nodeId")
    );
    // P1-1 regression: failed validation must NOT bump generation or wedge status
    assert_eq!(engine.find_in_thread_state().generation, 0);
    assert_eq!(
        engine.find_in_thread_state().status,
        HistorySearchStatus::Idle
    );

    // Valid remote thread without explicit machine auto-populates closed MachineRef
    let t1 = engine
        .begin_find_in_thread(&FindInThreadRequestInput {
            req_id: "rf-1".into(),
            thread_id: "goat2-remote:node-remote-2:thr-77".into(),
            query: "deploy".into(),
            machine: None,
            include_inherited: Some(false),
        })
        .expect("ticket 1");
    assert!(t1.should_dispatch);
    let parsed: ClientFrame =
        serde_json::from_value(t1.frame.expect("frame")).expect("valid ClientFrame::FindInThread");
    match parsed {
        ClientFrame::FindInThread {
            thread_id,
            machine,
            include_inherited,
            ..
        } => {
            assert_eq!(thread_id.as_str(), "thr-77");
            let m = machine.expect("auto machine");
            assert_eq!(m.node_id, "node-remote-2");
            assert_eq!(m.name, "node-remote-2");
            assert_eq!(include_inherited, Some(false));
        }
        other => panic!("unexpected frame: {other:?}"),
    }

    // P1-1 regression: subsequent invalid begin_find_in_thread leaves t1 in flight & applicable
    let invalid_req2 = engine.begin_find_in_thread(&FindInThreadRequestInput {
        req_id: "   ".into(),
        thread_id: "thr-77".into(),
        query: "deploy".into(),
        machine: None,
        include_inherited: None,
    });
    assert!(invalid_req2.is_err());
    assert_eq!(engine.find_in_thread_state().generation, t1.generation);

    // Cancel advances generation and fences t1 response
    let cancel_gen = engine.cancel_find_in_thread();
    assert!(cancel_gen > t1.generation);
    let resp = r#"{"threadFindMatches":{"threadId":"thr-77","matches":[],"total":0,"scannedThroughSeq":12}}"#;
    let outcome = engine
        .apply_find_in_thread_response(t1.generation, resp)
        .expect("stale ok");
    assert!(matches!(
        outcome,
        FindInThreadApplyOutcome::StaleIgnored { .. }
    ));
}

#[test]
fn begin_history_search_validation_error_does_not_poison_in_flight_search() {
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
    let t1 = engine.begin_history_search(&req1, false).expect("t1");
    assert_eq!(engine.history_state().generation, t1.generation);

    // Invalid req2 (limit 51) fails WITHOUT bumping generation or poisoning t1
    let mut bad_req2 = req1.clone();
    bad_req2.limit = Some(51);
    assert!(engine.begin_history_search(&bad_req2, false).is_err());
    assert_eq!(engine.history_state().generation, t1.generation);
    assert_eq!(
        engine.history_state().status,
        HistorySearchStatus::Searching
    );

    let ok_payload = r#"{"searchThreads":{"matches":[],"total":0,"hasMore":false,"truncated":false,"indexComplete":true}}"#;
    let applied = engine
        .apply_history_search_response(t1.generation, ok_payload, &Default::default())
        .expect("t1 still applies");
    assert!(matches!(applied, HistorySearchApplyOutcome::Applied { .. }));
}

#[test]
fn search_threads_cross_field_invariants_match_host_apply_scope() {
    let base = HistorySearchRequestInput {
        req_id: "r".into(),
        client_request_id: "c".into(),
        query: "migration".into(),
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

    // 1. Valid local-only project scope with hitsPerThread + contextMessages + since/until/roles
    let mut local_project = base.clone();
    local_project.scope = Some(HistorySearchScope::Project);
    local_project.project_ids = Some(vec!["proj-a".into(), "proj-b".into()]);
    local_project.include_archived = Some(true);
    local_project.titles_only = Some(false);
    local_project.kinds = Some(vec!["user".into(), "bot".into()]);
    local_project.exclude_side_chats = Some(true);
    local_project.limit = Some(50);
    local_project.offset = Some(10);
    local_project.since = Some("2026-01-01".into());
    local_project.until = Some("2026-12-31T23:59:59Z".into());
    local_project.roles = Some(vec!["user".into(), "assistant".into()]);
    local_project.hits_per_thread = Some(3);
    local_project.context_messages = Some(2);
    let local_frame = build_history_search_frame(&local_project).expect("valid local project");
    assert_eq!(local_frame["hitsPerThread"], 3);
    assert_eq!(local_frame["contextMessages"], 2);
    let parsed_local: ClientFrame =
        serde_json::from_value(local_frame).expect("valid ClientFrame::SearchThreads");
    assert!(matches!(parsed_local, ClientFrame::SearchThreads { .. }));

    // 2. Valid federated search with hosts (no local-only filters)
    let mut federated = base.clone();
    federated.scope = Some(HistorySearchScope::All);
    federated.hosts = Some(vec!["host-1".into()]);
    let fed_frame = build_history_search_frame(&federated).expect("valid federated");
    let parsed_fed: ClientFrame =
        serde_json::from_value(fed_frame).expect("valid federated ClientFrame");
    assert!(matches!(parsed_fed, ClientFrame::SearchThreads { .. }));

    // 3. P1-3 negative cross-field checks matching goat2-host-ws::search::ws::apply_scope
    let mut all_with_projects = base.clone();
    all_with_projects.project_ids = Some(vec!["proj-a".into()]);
    assert!(build_history_search_frame(&all_with_projects).is_err());

    let mut all_with_thread = base.clone();
    all_with_thread.thread_id = Some("thr-1".into());
    assert!(build_history_search_frame(&all_with_thread).is_err());

    let mut thread_with_hosts = base.clone();
    thread_with_hosts.scope = Some(HistorySearchScope::Thread);
    thread_with_hosts.thread_id = Some("thr-1".into());
    thread_with_hosts.hosts = Some(vec!["host-1".into()]);
    assert!(build_history_search_frame(&thread_with_hosts).is_err());

    let mut hosts_with_roles = base.clone();
    hosts_with_roles.hosts = Some(vec!["host-1".into()]);
    hosts_with_roles.roles = Some(vec!["user".into()]);
    assert!(build_history_search_frame(&hosts_with_roles).is_err());

    let mut hosts_with_context = base.clone();
    hosts_with_context.hosts = Some(vec!["host-1".into()]);
    hosts_with_context.context_messages = Some(1);
    assert!(build_history_search_frame(&hosts_with_context).is_err());

    // P2-3: astral reqId > 256 UTF-16 code units rejected
    let mut astral_req = base.clone();
    astral_req.req_id = "🚀".repeat(129); // 129 chars = 258 UTF-16 code units
    assert!(build_history_search_frame(&astral_req).is_err());
}

#[test]
fn in_thread_find_clears_entries_on_conversation_switch_and_highlights_multiline_query() {
    let mut engine = ConversationFindEngine::new();
    engine.open_find("env::thr-A".into(), Some("cat".into()), None);
    let snap_a = engine.update_find_entries(vec![
        ConversationFindEntry {
            id: "a-1".into(),
            text: "cat one".into(),
        },
        ConversationFindEntry {
            id: "a-2".into(),
            text: "cat two".into(),
        },
    ]);
    assert_eq!(snap_a.active_index, 1);
    assert_eq!(snap_a.counter_label, "2 of 2");

    // P1-2 regression: opening Thread B must clear Thread A entries immediately
    let snap_b = engine.open_find("env::thr-B".into(), Some("cat".into()), None);
    assert!(snap_b.matches.is_empty());
    assert_eq!(snap_b.counter_label, "0 of 0");
    assert!(engine.consume_auto_reveal().is_none());

    // Once Thread B entries arrive, auto-reveal fires for Thread B
    let snap_b_loaded = engine.update_find_entries(vec![ConversationFindEntry {
        id: "b-1".into(),
        text: "cat on B".into(),
    }]);
    assert_eq!(snap_b_loaded.matches.len(), 1);
    let revealed = engine.consume_auto_reveal().expect("reveals B");
    assert_eq!(revealed.entry_id, "b-1");

    // Close clears entries; closing wrong key does not close
    assert!(engine.close_find(Some("env::thr-A")).is_open);
    let closed = engine.close_find(Some("env::thr-B"));
    assert!(!closed.is_open);
    assert!(closed.matches.is_empty());

    // P2-2 regression: multiline / repeated whitespace query highlights flattened snippet
    let snippet = extract_snippet_with_highlights("hello   world\nagain", "hello   world", 16);
    assert_eq!(snippet.highlights.len(), 1);
    assert_eq!(snippet.highlights[0].start_utf16, 0);
    assert_eq!(snippet.highlights[0].length_utf16, 11); // "hello world"
}

#[test]
fn new_task_matches_model_options_uninstalled_and_inherited_antigravity_rules() {
    // 1. P1-4: Uninstalled non-Antigravity draft drops to fallback instead of allowing send
    let ctx_uninstalled = NewTaskProjectModelContext {
        providers: vec![
            NewTaskProviderInput {
                instance_id: "codex-uninstalled".into(),
                driver: "codex".into(),
                display_name: None,
                enabled: true,
                project_enabled_override: None,
                installed: false,
                auth_status: Some("authenticated".into()),
                availability: Some("available".into()),
                continuation_group_key: None,
                hidden_models: vec![],
                model_order: vec![],
                update_required_models: vec![],
                models: vec![ModelCatalogEntryInput {
                    slug: "gpt-5".into(),
                    name: "GPT-5".into(),
                    sub_provider: None,
                    is_default: true,
                    is_legacy: false,
                    is_custom: false,
                    capabilities: None,
                }],
            },
            NewTaskProviderInput {
                instance_id: "claude-ok".into(),
                driver: "claudeAgent".into(),
                display_name: None,
                enabled: true,
                project_enabled_override: None,
                installed: true,
                auth_status: Some("authenticated".into()),
                availability: Some("available".into()),
                continuation_group_key: None,
                hidden_models: vec![],
                model_order: vec![],
                update_required_models: vec![],
                models: vec![ModelCatalogEntryInput {
                    slug: "sonnet".into(),
                    name: "Sonnet".into(),
                    sub_provider: None,
                    is_default: true,
                    is_legacy: false,
                    is_custom: false,
                    capabilities: Some(ModelCapabilitiesInput {
                        supports_reasoning_effort: true,
                        supported_efforts: vec!["low".into(), "high".into()],
                        default_effort: Some("high".into()),
                        option_descriptors: Some(vec![]), // P2-5: empty descriptors strips all options
                    }),
                }],
            },
        ],
        locked_provider_instance_id: None,
        include_hidden: false,
        draft_selection: Some(NormalizedModelSelection {
            instance_id: "codex-uninstalled".into(),
            model: "gpt-5".into(),
            model_label: None,
            effort: None,
            options: vec![],
        }),
        project_default_selection: None,
        sticky_selection: Some(NormalizedModelSelection {
            instance_id: "claude-ok".into(),
            model: "sonnet".into(),
            model_label: None,
            effort: None,
            options: vec![ProviderOptionSelection {
                id: "staleOpt".into(),
                value: NewTaskOptionValue::Bool(true),
            }],
        }),
        catalog_loaded: true,
    };
    let (sel, reason) = resolve_new_task_selection(&ctx_uninstalled);
    let sel = sel.expect("falls back to selectable claude-ok");
    assert_eq!(sel.instance_id, "claude-ok");
    assert!(
        sel.options.is_empty(),
        "Some(vec![]) strips unsupported options"
    );
    assert!(reason.is_none());

    // 2. P1-4: Inherited Antigravity sticky selection stays and surfaces AntigravityUnavailable
    let ctx_ag_sticky = NewTaskProjectModelContext {
        providers: vec![
            NewTaskProviderInput {
                instance_id: "ag-1".into(),
                driver: "antigravity".into(),
                display_name: Some("Antigravity".into()),
                enabled: true,
                project_enabled_override: None,
                installed: true,
                auth_status: Some("authenticated".into()),
                availability: Some("unavailable".into()),
                continuation_group_key: None,
                hidden_models: vec![],
                model_order: vec![],
                update_required_models: vec![],
                models: vec![ModelCatalogEntryInput {
                    slug: "gemini-4-neon".into(),
                    name: "Gemini Neon".into(),
                    sub_provider: None,
                    is_default: true,
                    is_legacy: false,
                    is_custom: false,
                    capabilities: None,
                }],
            },
            ctx_uninstalled.providers[1].clone(),
        ],
        locked_provider_instance_id: None,
        include_hidden: false,
        draft_selection: None,
        project_default_selection: None,
        sticky_selection: Some(NormalizedModelSelection {
            instance_id: "ag-1".into(),
            model: "gemini-4-neon".into(),
            model_label: None,
            effort: None,
            options: vec![],
        }),
        catalog_loaded: true,
    };
    let (ag_sel, ag_reason) = resolve_new_task_selection(&ctx_ag_sticky);
    assert_eq!(
        ag_sel.expect("keeps antigravity sticky").instance_id,
        "ag-1"
    );
    assert_eq!(
        ag_reason,
        Some(NewTaskUnavailableModelReason::AntigravityUnavailable)
    );
}

#[test]
fn awareness_capsule_icon_extreme_timestamps_and_pr_watch_filtering() {
    // P1-6 regression: extreme i64 timestamps must never overflow/panic
    assert_eq!(format_agent_duration(-5), "0ms");
    assert_eq!(format_agent_duration(0), "1ms");
    assert_eq!(format_agent_duration(999), "999ms");
    assert_eq!(format_agent_duration(9_960), "10s");
    assert_eq!(format_agent_duration(59_000), "59s");
    assert_eq!(format_agent_duration(3_665_000), "1h 1m 5s");
    assert!(!format_agent_duration(i64::MAX).is_empty());

    let extreme_agent = AgentSnapshotInput {
        id: "ag-extreme".into(),
        thread_id: "t1".into(),
        run_id: None,
        title: Some("Extreme".into()),
        prompt: String::new(),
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
        started_at_ms: Some(-10),
        completed_at_ms: None,
        updated_at_ms: 0,
        child_kind: None,
    };
    let row = resolve_agent_sheet_row(&extreme_agent, "env-1", &BTreeMap::new(), i64::MAX);
    assert!(row.elapsed_label.is_some());

    // P1-5 regression: primary_icon is strictly "eye" | "hourglass" | "terminal"
    let subagent_waiting = vec![BackgroundWorkItemInput {
        task_id: "sub-1".into(),
        kind: BackgroundWorkKind::Subagent,
        label: "Worker".into(),
        description: None,
        child_thread_id: Some("c1".into()),
        waiting: true,
        child_kind: None,
    }];
    let bg_wait = project_background_work_rollup(&subagent_waiting, &[], false).expect("rollup");
    assert_eq!(bg_wait.primary_icon, "hourglass");
    assert_eq!(bg_wait.rows[0].symbol, "person.2");

    let subagent_running = vec![BackgroundWorkItemInput {
        task_id: "sub-1".into(),
        kind: BackgroundWorkKind::Subagent,
        label: "Worker".into(),
        description: None,
        child_thread_id: Some("c1".into()),
        waiting: false,
        child_kind: None,
    }];
    let bg_run = project_background_work_rollup(&subagent_running, &[], false).expect("rollup");
    assert_eq!(bg_run.primary_icon, "terminal");

    // P2-4: unnamed "background_task" label falls back to title
    let unnamed_bg = vec![BackgroundWorkItemInput {
        task_id: "bg-1".into(),
        kind: BackgroundWorkKind::BackgroundTask,
        label: "background_task".into(),
        description: None,
        child_thread_id: None,
        waiting: false,
        child_kind: None,
    }];
    let bg_unnamed = project_background_work_rollup(&unnamed_bg, &[], false).expect("unnamed");
    assert_eq!(bg_unnamed.capsule_label, bg_unnamed.title);

    // Busy parent suppresses PR watches; explicit PR watch gets "eye" icon
    let watches = vec![
        BackgroundWorkPrWatchInput {
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: 1,
            automatic: true,
            dismissed: false,
            closed_or_merged: false,
            checks_pending: true,
            review_required: false,
        },
        BackgroundWorkPrWatchInput {
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: 2,
            automatic: false,
            dismissed: false,
            closed_or_merged: false,
            checks_pending: false,
            review_required: true,
        },
    ];
    assert!(project_background_work_rollup(&[], &watches, true).is_none());
    let bg_pr = project_background_work_rollup(&[], &watches, false).expect("PR #2 watch");
    assert_eq!(bg_pr.total_count, 1);
    assert!(bg_pr.waiting);
    assert_eq!(bg_pr.rows[0].label, "PR #2 review");
    assert_eq!(bg_pr.primary_icon, "eye");
}

fn history_request(query: &str) -> HistorySearchRequestInput {
    serde_json::from_value(serde_json::json!({
        "reqId": "req",
        "clientRequestId": "creq",
        "query": query
    }))
    .expect("request")
}

#[test]
fn failed_history_response_settles_failed_instead_of_searching_or_empty() {
    let mut engine = ConversationFindEngine::new();
    let failures = [
        "",
        "not json",
        "{}",
        r#"{"searchThreads":{"matches":"oops"}}"#,
        // Rows that cannot be read are a broken answer, never "no results".
        r#"{"searchThreads":{"matches":[{"title":"no id"}],"total":1}}"#,
        r#"{"type":"error","code":"timeout","message":"Search timed out"}"#,
    ];
    for raw in failures {
        // Earlier hits must not survive a failure either.
        let seeded = engine
            .begin_history_search(&history_request("alpha"), true)
            .expect("seed");
        engine
            .apply_history_search_response(
                seeded.generation,
                r#"{"searchThreads":{"matches":[{"threadId":"t1"}],"total":1}}"#,
                &Default::default(),
            )
            .expect("seed applies");
        assert_eq!(engine.history_state().hits.len(), 1);

        let ticket = engine
            .begin_history_search(&history_request("beta"), true)
            .expect("ticket");
        let result =
            engine.apply_history_search_response(ticket.generation, raw, &Default::default());
        assert!(result.is_err(), "{raw:?} must be reported as a failure");
        let state = engine.history_state();
        assert_eq!(state.status, HistorySearchStatus::Failed, "{raw:?}");
        assert!(state.hits.is_empty(), "{raw:?}");
        assert!(
            state.error_message.is_some_and(|m| !m.trim().is_empty()),
            "{raw:?}"
        );
    }
}

#[test]
fn failed_find_in_thread_response_settles_failed_and_drops_the_old_result() {
    let mut engine = ConversationFindEngine::new();
    let request: FindInThreadRequestInput = serde_json::from_value(serde_json::json!({
        "reqId": "f1", "threadId": "thr-1", "query": "deploy"
    }))
    .expect("request");
    for raw in [
        "{}",
        r#"{"threadFindMatches":{"matches":[{"occurrence":0}],"total":1}}"#,
        r#"{"type":"command_result","ok":false,"error":{"code":"timeout","message":"Timed out"}}"#,
    ] {
        let seeded = engine.begin_find_in_thread(&request).expect("seed");
        engine
            .apply_find_in_thread_response(
                seeded.generation,
                r#"{"threadFindMatches":{"threadId":"thr-1","matches":[],"total":0}}"#,
            )
            .expect("empty result is a success");
        assert_eq!(
            engine.find_in_thread_state().status,
            HistorySearchStatus::Done
        );

        let ticket = engine.begin_find_in_thread(&request).expect("ticket");
        assert!(
            engine
                .apply_find_in_thread_response(ticket.generation, raw)
                .is_err()
        );
        let state = engine.find_in_thread_state();
        assert_eq!(state.status, HistorySearchStatus::Failed, "{raw:?}");
        assert!(state.result.is_none(), "{raw:?}");
        assert!(state.error_message.is_some(), "{raw:?}");
    }
}

#[test]
fn unavailable_hosts_and_late_error_calls_keep_the_search_outcome_exact() {
    let mut engine = ConversationFindEngine::new();
    let ticket = engine
        .begin_history_search(&history_request("alpha"), true)
        .expect("ticket");
    let raw = r#"{"searchThreads":{"matches":[],"total":0,
        "unavailableHosts":[{"host":"mac-mini","name":"Mac Mini","reason":"timed_out"}]}}"#;
    engine
        .apply_history_search_response(ticket.generation, raw, &Default::default())
        .expect("partial answer applies");
    let state = engine.history_state();
    assert_eq!(state.status, HistorySearchStatus::Done);
    assert_eq!(state.unavailable_hosts[0].name, "Mac Mini");
    assert_eq!(state.unavailable_hosts[0].reason, "timed_out");

    // iOS reports the thrown error back; that must not replace the host's own message or code.
    let ticket = engine
        .begin_history_search(&history_request("beta"), true)
        .expect("ticket");
    let raw = r#"{"ok":false,"error":{"code":"timeout","message":"Search timed out"}}"#;
    let error = engine
        .apply_history_search_response(ticket.generation, raw, &Default::default())
        .expect_err("host error");
    assert_eq!(error.host_code(), Some("timeout"));
    engine.apply_history_search_error(ticket.generation, "generic".into(), false);
    let state = engine.history_state();
    assert_eq!(state.status, HistorySearchStatus::Failed);
    assert_eq!(state.error_message.as_deref(), Some("Search timed out"));
    assert_eq!(state.error_code.as_deref(), Some("timeout"));
    assert!(state.unavailable_hosts.is_empty());

    // The next search starts without the old failure.
    engine
        .begin_history_search(&history_request("gamma"), true)
        .expect("ticket");
    let state = engine.history_state();
    assert_eq!((state.error_message, state.error_code), (None, None));
}

#[test]
fn subthread_rows_are_named_and_never_offer_the_subagent_stop() {
    let mut item: BackgroundWorkItemInput = serde_json::from_value(serde_json::json!({
        "taskId": "s1", "kind": "subagent", "label": "Lane R5",
        "childThreadId": "c1", "childKind": "launched_subthread"
    }))
    .expect("item");
    let rollup =
        project_background_work_rollup(std::slice::from_ref(&item), &[], false).expect("rollup");
    assert_eq!(rollup.rows[0].child_kind, AgentChildKind::Subthread);
    assert_eq!(rollup.rows[0].kind_label, "Subthread");
    assert_eq!(rollup.rows[0].child_thread_id.as_deref(), Some("c1"));
    let mut subagent = item.clone();
    subagent.child_kind = None;
    // A command never runs in a child thread, whatever the client says.
    item.kind = BackgroundWorkKind::Command;
    let rollup = project_background_work_rollup(&[item.clone(), subagent], &[], false);
    let rows = rollup.expect("rollup").rows;
    assert_eq!(rows[0].child_kind, AgentChildKind::Subagent);
    assert_eq!(rows[1].child_kind, AgentChildKind::None);
    item.kind = BackgroundWorkKind::Subagent;
    let mut second = item.clone();
    second.child_kind = Some(AgentChildKind::Subagent);
    let rollup = project_background_work_rollup(&[item, second], &[], false).expect("rollup");
    assert_eq!(rollup.title, "Running 1 subagent and 1 subthread");

    let mut agent: AgentSnapshotInput = serde_json::from_value(serde_json::json!({
        "id": "a1", "threadId": "t1", "status": "running", "origin": "app_owned",
        "childThreadId": "c1", "updatedAtMs": 1
    }))
    .expect("agent");
    assert!(resolve_agent_stop_target(&agent).is_some());
    agent.child_kind = Some(AgentChildKind::Subthread);
    assert!(resolve_agent_stop_target(&agent).is_none());
    let row = resolve_agent_sheet_row(&agent, "env", &BTreeMap::new(), 2);
    assert_eq!(row.open_hint, "Opens this subthread");
}

#[test]
fn fleet_draft_send_gate_names_what_it_starts_and_never_defers() {
    let gate = |connected: bool, selectable: Option<bool>, fleet: bool, kind: &str| {
        let input: NewTaskSendGateInput = serde_json::from_value(serde_json::json!({
            "draftId": "d", "hasProject": true, "text": "go", "attachmentCount": 0,
            "failedAttachmentCount": 0, "pendingFleetAttachmentCount": 0, "isFleetDraft": fleet,
            "isCloneBlocking": false, "isSubmitting": false, "isVoiceRecording": false,
            "isCheckingOut": false, "hydrationFailed": false,
            "isEnvironmentConnected": connected, "canOperate": true, "workspaceMode": "local",
            "isGitRepository": true, "hasEffectiveSelection": true,
            "fleetMachineSelectable": selectable, "childKind": kind
        }))
        .expect("gate input");
        resolve_new_task_send_gate(&input)
    };
    assert!(gate(true, None, true, "none").allowed);
    // A local draft still queues offline.
    assert!(gate(false, None, false, "none").allowed);
    for (connected, selectable) in [(false, None), (true, Some(false))] {
        let blocked = gate(connected, selectable, true, "subthread");
        assert!(!blocked.allowed);
        assert_eq!(blocked.block_code, Some(NewTaskSendBlockCode::FleetOffline));
        assert_eq!(
            blocked.block_reason.as_deref(),
            Some("Reconnect to start a subthread on this machine.")
        );
    }
}
