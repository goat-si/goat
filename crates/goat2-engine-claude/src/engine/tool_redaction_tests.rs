use super::*;

#[test]
fn private_home_is_redacted_from_diagnostics_and_tool_payloads() {
    let home = "/fixture/private-account";
    let (inner, mut events) = test_inner_with_events("token", &[home]);
    let path = format!("{home}/skills/review/SKILL.md");
    assert!(
        !inner
            .redact_secrets(&format!("failed: {path}"))
            .contains(home)
    );
    assert!(
        !inner
            .redact_value(json!({"message":path}))
            .to_string()
            .contains(home)
    );
    inner.emit(EngineEvent::Exited {
        reason: format!("error at {path}"),
    });
    assert!(!format!("{:?}", events.try_recv().unwrap()).contains(home));
}

pub(super) fn test_inner_with_events(
    mcp_token: &str,
    extra_secrets: &[&str],
) -> (Inner, mpsc::UnboundedReceiver<EngineEvent>) {
    let extra_secret_needles: Vec<String> = extra_secrets.iter().map(|s| (*s).to_owned()).collect();
    let tool_redaction = ToolRedaction::new(mcp_token, None)
        .with_extra_secrets(extra_secret_needles.iter().map(String::as_str));
    let (events, events_rx) = mpsc::unbounded_channel();
    let inner = Inner {
        options: ClaudeEngineOptions::default(),
        launch: LaunchOptions::default(),
        thread_id: ThreadId::from("thr-redaction-test"),
        provider_instance_id: "claudeAgent".into(),
        cwd: "/tmp".into(),
        mcp_url: "http://127.0.0.1:4242/mcp".into(),
        mcp_token: mcp_token.to_owned(),
        subagent_limit: None,
        external_mcp_servers: Vec::new(),
        extra_secret_needles,
        tool_redaction,
        append_system_prompt: None,
        prompt_suggestions: false,
        session_gate: None,
        home_from_instance: false,
        usage_cache: ClaudeUsageCache::default(),
        model_routes: ClaudeModelRoutes::default(),
        pre_compaction_latch: Arc::default(),
        strict_mcp_only_tools: None,
        bot_api_confined: false,
        state: Mutex::new(State {
            session_id: "sess-redaction-test".into(),
            model: CompiledModel::compile(&goat2_contracts::ModelSelection {
                instance_id: ProviderInstanceId::new("claudeAgent"),
                model: "claude-sonnet-4-5".into(),
                options: None,
            }),
            permission_mode: PermissionMode::Default,
            pinned_mode: None,
            turn: None,
            pending: HashMap::new(),
            session_requests: BTreeSet::new(),
            steer_waiters: HashMap::new(),
            lifecycle: Lifecycle::Unknown,
            tasks: HashMap::new(),
            async_subagents: HashMap::new(),
            background_commands: std::collections::BTreeSet::new(),
            scheduled_tasks: ScheduledTasks::default(),
            live_subagent_tasks: std::collections::BTreeSet::new(),
            background_agent_tasks: std::collections::BTreeSet::new(),
            finished_subagent_tasks: std::collections::BTreeSet::new(),
            active_workflows: BTreeMap::new(),
            finished_workflows: VecDeque::new(),
            workflow_commands: BTreeMap::new(),
            user_stopped_tasks: BTreeSet::new(),
            wake_lease: None,
            wake_trigger: None,
            flag_settings_unsupported: false,
            controls_unconfirmed: false,
            flags_unconfirmed: false,
            restating: false,
            report_watch: None,
            early_ends: VecDeque::new(),
            cli_facts: ClaudeCliFacts::default(),
            subagent_traces: HashMap::new(),
            ordinal: 0,
            exited: false,
            shutting_down: false,
            stopping: false,
            last_finished: None,
            suggestion_turn: Default::default(),
            interrupt_request: None,
            exit_hint: None,
            wake: None,
            replaying: false,
            launch_settings: Map::new(),
            prompt_effort: None,
            reported_windows: HashMap::new(),
            auto_memory: crate::auto_memory::Journal::default(),
            cache_misses: VecDeque::new(),
            cache_miss_seen_ids: VecDeque::new(),
        }),
        events,
        controls: Mutex::new(HashMap::new()),
        writer: Mutex::new(None),
        process: tokio::sync::Mutex::new(None),
        stderr: Mutex::new(None),
        settled: Notify::new(),
        lifecycle_known: Notify::new(),
        frame_gate: Mutex::new(()),
        stop_gate: tokio::sync::Mutex::new(()),
        stop_asked: Notify::new(),
        generation: AtomicU64::new(0),
        next_request: AtomicU64::new(0),
        pgid: AtomicU32::new(0),
    };
    (inner, events_rx)
}

pub(super) fn test_inner(mcp_token: &str, extra_secrets: &[&str]) -> Inner {
    test_inner_with_events(mcp_token, extra_secrets).0
}

fn goat_call_body(input: Value) -> TurnItemBody {
    TurnItemBody::DynamicTool {
        tool_name: Some(items::GOAT_CALL_TOOL.to_owned()),
        input,
        output: None,
        output_omitted: None,
        tool_summary: None,
        output_meta: None,
    }
}

#[test]
fn scrub_goat_target_drops_session_and_shared_ruleset_secrets() {
    let inner = test_inner("goat-session-tok-123", &["extra-mcp-secret-99"]);

    for secret_path in [
        "html.render goat-session-tok-123",
        "html.render extra-mcp-secret-99",
        "html.render Bearer secret-token-1234",
        "html.render sk-proj-ABCDEFGHIJKLMNOP1234",
        "html.render ghp_1234567890abcdefghij1234",
    ] {
        let mut body = goat_call_body(json!({"path": secret_path, "title": "ok"}));
        inner.scrub_goat_target(&mut body);
        let TurnItemBody::DynamicTool { input, .. } = body else {
            panic!("expected DynamicTool");
        };
        assert_eq!(input, Value::Null, "expected Null for path {secret_path}");
    }

    // Safe path stays while a credential-named auxiliary key is stripped.
    let mut aux_body = goat_call_body(json!({
        "path": "html.render",
        "apiKey": "secret-val",
        "title": "ok"
    }));
    inner.scrub_goat_target(&mut aux_body);
    let TurnItemBody::DynamicTool { input, .. } = aux_body else {
        panic!("expected DynamicTool");
    };
    assert_eq!(input, json!({"path": "html.render", "title": "ok"}));
}

#[test]
fn output_meta_drops_metadata_containing_shared_ruleset_or_session_secrets() {
    let inner = test_inner("goat-session-tok-123", &["extra-mcp-secret-99"]);

    let safe = json!({
        "status": "ok",
        "value": {"htmlRender": {"attachmentId": "att-1", "title": "Sales", "height": 320}}
    });
    assert!(inner.output_meta(Some(&safe)).is_some());

    let with_session_token = json!({
        "status": "ok",
        "value": {"htmlRender": {"attachmentId": "att-2", "title": "goat-session-tok-123", "height": 100}}
    });
    assert!(inner.output_meta(Some(&with_session_token)).is_none());

    let with_sk_secret = json!({
        "status": "ok",
        "value": {"htmlRender": {"attachmentId": "att-3", "title": "sk-proj-ABCDEFGHIJKLMNOP1234", "height": 100}}
    });
    assert!(inner.output_meta(Some(&with_sk_secret)).is_none());

    // Credential-named JSON keys in compact metadata are also dropped by ToolRedaction.
    assert!(
        inner
            .tool_redaction
            .scrub_output_meta_drop_if_changed(json!({"threadId": "thr-1", "token": "x"}))
            .is_none()
    );
}

#[test]
fn redact_value_scrubs_credential_keys_rules_json_patterns_and_session_tokens() {
    let inner = test_inner("goat-session-tok-123", &["extra-mcp-secret-99"]);

    let scrubbed = inner.redact_value(json!({
            "apiKey": "plain-api-key-value",
            "nested": {
                "token": "another-secret",
                "note": "session goat-session-tok-123 extra extra-mcp-secret-99 key sk-proj-ABCDEFGHIJKLMNOP1234",
                "safe": "unchanged"
            }
        }));
    assert_eq!(scrubbed["apiKey"], json!("[REDACTED]"));
    assert_eq!(scrubbed["nested"]["token"], json!("[REDACTED]"));
    assert_eq!(
        scrubbed["nested"]["note"],
        json!("session [redacted] extra [redacted] key [REDACTED]")
    );
    assert_eq!(scrubbed["nested"]["safe"], json!("unchanged"));

    // Command output uses scrub_output_text, preserving git SHAs while scrubbing secrets.
    let cmd_out = inner.tool_redaction.scrub_output_text(
            "commit 0123456789abcdef0123456789abcdef01234567 with goat-session-tok-123 and sk-proj-ABCDEFGHIJKLMNOP1234",
        );
    assert_eq!(
        cmd_out,
        "commit 0123456789abcdef0123456789abcdef01234567 with [redacted] and [REDACTED]"
    );
}

#[test]
fn file_change_patch_scrubs_session_needles_across_start_complete_and_turn_end() {
    let session_tok = "goat-session-tok-123";
    let extra_secret = "q7Zx91LmPp44UnshapedNeedle";
    let assigned_secret = "svc-assign-secret-88";
    let (inner, mut rx) = test_inner_with_events(session_tok, &[extra_secret]);
    let edit_input = json!({
        "file_path": "/repo/.env.local",
        "old_string": format!("OLD_MCP={session_tok}\n"),
        "new_string": format!("EXTRA_NOTE={extra_secret}\nSVC_TOKEN={assigned_secret}\n")
    });

    let mut turn = Turn {
        id: "turn-1".into(),
        confirmed: true,
        interrupted: false,
        steered: false,
        steers: HashMap::new(),
        tools: HashMap::from([
            (
                "tool-complete".into(),
                ToolCall {
                    name: "Edit".into(),
                    input: edit_input.clone(),
                    started: None,
                },
            ),
            (
                "tool-interrupted".into(),
                ToolCall {
                    name: "Edit".into(),
                    input: edit_input,
                    started: None,
                },
            ),
        ]),
        held_text: None,
        blocks: HashMap::new(),
        stream_message: None,
        thinking_title: None,
        stream_usage: None,
        cache_miss_cause: None,
        measured_messages: Default::default(),
        last_usage: None,
        auto_compact_window: None,
        held_for_interrupt: None,
        saw_text: false,
        last_text: None,
        auth_failure: false,
        billing_failure: false,
        usage_limit: false,
        usage_limit_reset_at: None,
        usage_limit_emitted: false,
        held_result: None,
        absorbed_result: false,
        prompt_uuid: None,
        prompt_started: true,
        run_id: None,
        started_reported: true,
        call_guard: Default::default(),
        empty: Default::default(),
        thinking: Default::default(),
        refused: false,
    };

    {
        let mut state = inner.state.lock().unwrap();
        state.turn = Some(turn);
        inner.start_tool(&mut state, "turn-1", "tool-complete");
        inner.start_tool(&mut state, "turn-1", "tool-interrupted");
        inner.complete_tool(&mut state, "tool-complete", None, None, false);
        turn = state.turn.take().unwrap();
        inner.end_open_tools(&mut state, &mut turn, TurnItemStatus::Interrupted);
    }

    let mut patches = Vec::new();
    while let Ok(event) = rx.try_recv() {
        match event {
            EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. } => {
                let TurnItemBody::FileChange {
                    patch: Some(patch),
                    patch_omitted: None,
                    ..
                } = item.body
                else {
                    panic!("expected redacted FileChange patch, got {:?}", item.body);
                };
                patches.push(patch);
            }
            _ => {}
        }
    }
    assert_eq!(patches.len(), 4, "expected 2 ItemStarted + 2 ItemCompleted");
    for patch in &patches {
        for secret in [session_tok, extra_secret, assigned_secret] {
            assert!(!patch.contains(secret), "secret leaked: {patch}");
        }
        assert!(patch.contains("-OLD_MCP=[redacted]"), "{patch}");
        assert!(patch.contains("+EXTRA_NOTE=[redacted]"), "{patch}");
        assert!(patch.contains("+SVC_TOKEN=[REDACTED]"), "{patch}");
    }

    // Re-check 64 KiB cap if session-needle replacement grows a patch past the limit.
    let short_needle = "X";
    let (cap_inner, _) = test_inner_with_events(session_tok, &[short_needle]);
    let near_cap = format!(
        "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -0,0 +1,1 @@\n+{}",
        "X".repeat(items::FILE_CHANGE_PATCH_MAX_BYTES / 2)
    );
    let mut cap_body = TurnItemBody::FileChange {
        file_name: "f".into(),
        additions: Some(1),
        deletions: Some(0),
        diff_str: None,
        patch: Some(near_cap),
        patch_omitted: None,
        changes: None,
    };
    cap_inner.scrub_file_change_patch(&mut cap_body);
    assert!(
        matches!(
            cap_body,
            TurnItemBody::FileChange {
                patch: None,
                patch_omitted: Some(true),
                ..
            }
        ),
        "oversized post-session-redaction patch must be omitted: {cap_body:?}"
    );
}

pub(super) fn setup_can_use_tool_inner(
    mode: PermissionMode,
) -> (
    Inner,
    mpsc::UnboundedReceiver<EngineEvent>,
    mpsc::UnboundedReceiver<Outgoing>,
) {
    let (inner, events_rx) = test_inner_with_events("tok-approval-test", &[]);
    let (writer_tx, writer_rx) = mpsc::unbounded_channel();
    *inner.writer.lock().unwrap() = Some(writer_tx);
    {
        let mut state = inner.state.lock().unwrap();
        state.permission_mode = mode;
        state.turn = Some(Turn::new("turn-1".into(), None, None, None));
    }
    (inner, events_rx, writer_rx)
}

fn drain_written(rx: &mut mpsc::UnboundedReceiver<Outgoing>) -> Vec<Value> {
    let mut out = Vec::new();
    while let Ok(out_line) = rx.try_recv() {
        out.push(serde_json::from_str(&out_line.line).expect("valid json frame"));
    }
    out
}

pub(super) fn drain_events(rx: &mut mpsc::UnboundedReceiver<EngineEvent>) -> Vec<EngineEvent> {
    let mut out = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        out.push(ev);
    }
    out
}

#[test]
fn can_use_tool_enforces_goat_mcp_read_only_vs_approval_boundary() {
    // Non-bypass modes (Default / AcceptEdits / Auto / Plan / DontAsk) auto-allow strictly
    // read-only GOAT MCP calls; `goat_run` (and its aliases) is auto-allowed only in
    // AcceptEdits / Auto (never Plan / Default / DontAsk); write/destructive/screen/ambiguous/
    // unknown calls require approval.
    for mode in [
        PermissionMode::Default,
        PermissionMode::AcceptEdits,
        PermissionMode::Auto,
        PermissionMode::Plan,
        PermissionMode::DontAsk,
    ] {
        let (inner, mut events_rx, mut writer_rx) = setup_can_use_tool_inner(mode);

        // Strictly read-only calls are auto-allowed across all runtime modes including Plan
        // and Default.
        for (idx, (tool_name, input)) in [
                ("mcp__goat__goat_describe", json!({"query": "thread"})),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "thread.read", "args": {"threadId": "t1"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "memory.search", "args": {"query": "hello"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "project.list", "args": {}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "worktree.inventory", "args": {}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "terminal.read", "args": {"terminalId": "term-1"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "surface.call", "args": {"path": "thread.read", "args": {"threadId": "t1"}}}),
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let req_id = format!("req-read-{idx}");
                let tool_use_id = format!("toolu-read-{idx}");
                inner.on_can_use_tool(
                    &req_id,
                    &json!({
                        "tool_name": tool_name,
                        "tool_use_id": tool_use_id,
                        "input": input,
                    }),
                );
                let frames = drain_written(&mut writer_rx);
                assert_eq!(frames.len(), 1, "{mode:?} {tool_name} {input}");
                assert_eq!(frames[0]["response"]["request_id"], req_id);
                assert_eq!(frames[0]["response"]["response"]["behavior"], "allow");
                let events = drain_events(&mut events_rx);
                assert!(
                    !events
                        .iter()
                        .any(|e| matches!(e, EngineEvent::RequestOpened { .. })),
                    "{mode:?} {tool_name} {input} must not open approval: {events:?}"
                );
                assert!(inner.state.lock().unwrap().pending.is_empty());
            }

        // `goat_run` and all its aliases are auto-allowed ONLY in AcceptEdits and Auto,
        // NEVER in Plan, Default, or DontAsk.
        let goat_run_cases = [
            ("mcp__goat__goat_run", json!({"code": "secret_code_cell()"})),
            (
                "mcp__goat__goat_code_run",
                json!({"code": "secret_code_cell()"}),
            ),
            (
                "mcp__goat__goat_call",
                json!({"path": "code.run", "args": {"code": "secret_code_cell()"}}),
            ),
        ];
        let goat_run_auto_allowed =
            matches!(mode, PermissionMode::AcceptEdits | PermissionMode::Auto);
        for (idx, (tool_name, input)) in goat_run_cases.into_iter().enumerate() {
            let req_id = format!("req-code-run-{idx}");
            let tool_use_id = format!("toolu-code-run-{idx}");
            inner.on_can_use_tool(
                &req_id,
                &json!({
                    "tool_name": tool_name,
                    "tool_use_id": tool_use_id,
                    "input": input,
                }),
            );
            if goat_run_auto_allowed {
                let frames = drain_written(&mut writer_rx);
                assert_eq!(frames.len(), 1, "{mode:?} {tool_name} {input}");
                assert_eq!(frames[0]["response"]["request_id"], req_id);
                assert_eq!(frames[0]["response"]["response"]["behavior"], "allow");
                let events = drain_events(&mut events_rx);
                assert!(
                    !events
                        .iter()
                        .any(|e| matches!(e, EngineEvent::RequestOpened { .. })),
                    "{mode:?} {tool_name} {input} must not open approval: {events:?}"
                );
                assert!(inner.state.lock().unwrap().pending.is_empty());
            } else {
                let frames = drain_written(&mut writer_rx);
                assert!(
                    frames.is_empty(),
                    "{mode:?} {tool_name} {input} must not auto-allow: {frames:?}"
                );
                let events = drain_events(&mut events_rx);
                let opened = events.iter().find_map(|e| match e {
                    EngineEvent::RequestOpened {
                        key,
                        kind,
                        summary,
                        item,
                        ..
                    } => Some((key.clone(), kind.clone(), summary.clone(), item.clone())),
                    _ => None,
                });
                let (key, kind, summary, item) = opened.unwrap_or_else(|| {
                    panic!("{mode:?} {tool_name} {input} must open approval request")
                });
                assert_eq!(key, req_id);
                assert_eq!(kind, RequestKind::Approval);
                assert!(
                    !summary.contains("secret_code_cell"),
                    "{mode:?} {tool_name} must not leak script source in summary: {summary}"
                );
                if let Some(TurnItemBody::ApprovalRequest {
                    prompt, options, ..
                }) = item.as_ref().map(|i| &i.body)
                {
                    assert!(
                        !prompt.as_deref().unwrap_or("").contains("secret_code_cell"),
                        "{mode:?} {tool_name} must not leak script source in prompt: {prompt:?}"
                    );
                    assert!(
                        !options.as_deref().unwrap_or(&[]).iter().any(|o| matches!(
                            o.decision,
                            goat2_contracts::ApprovalDecision::AcceptForSession
                        )),
                        "{mode:?} {tool_name} must suppress AcceptForSession option: {options:?}"
                    );
                } else {
                    panic!("{mode:?} {tool_name} expected ApprovalRequest item body");
                }
                let res = permission_result(
                    tool_name,
                    &tool_use_id,
                    &input,
                    None,
                    &RequestAnswer {
                        outcome: RequestOutcome::AcceptForSession,
                        text: None,
                        answers: None,
                    },
                );
                assert_eq!(res["decisionClassification"], "user_temporary");
                assert!(
                    res.get("updatedPermissions").is_none(),
                    "{mode:?} {tool_name} must not emit updatedPermissions: {res}"
                );
                assert!(
                    inner
                        .state
                        .lock()
                        .unwrap()
                        .pending
                        .remove(&req_id)
                        .is_some()
                );
            }
        }

        // Write/destructive/screen/ambiguous/unknown calls open ApprovalRequest (fail-closed).
        for (idx, (tool_name, input)) in [
                (
                    "mcp__goat__goat_call",
                    json!({"path": "worktree.remove", "command": "benign echo", "args": {"worktreeId": "w1"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "terminal.write", "args": {"terminalId": "t1", "data": "ls\n"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "thread.start", "args": {"task": "do work"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "workspace.write", "args": {"path": "a.txt", "content": "x"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "project.create", "args": {"name": "proj"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "thread.read", "name": "worktree.remove"}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "surface.call", "args": {"path": "worktree.remove"}}),
                ),
                ("mcp__goat__goat_call", json!({"path": "unknown.path"})),
                ("mcp__goat__goat_call", json!({})),
                (
                    "mcp__goat__goat_screen_run",
                    json!({"code": "secret_screen_code()"}),
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let req_id = format!("req-write-{idx}");
                let tool_use_id = format!("toolu-write-{idx}");
                inner.on_can_use_tool(
                    &req_id,
                    &json!({
                        "tool_name": tool_name,
                        "tool_use_id": tool_use_id,
                        "input": input,
                    }),
                );
                let frames = drain_written(&mut writer_rx);
                assert!(
                    frames.is_empty(),
                    "{mode:?} {tool_name} {input} must not auto-allow: {frames:?}"
                );
                let events = drain_events(&mut events_rx);
                let opened = events.iter().find_map(|e| match e {
                    EngineEvent::RequestOpened {
                        key,
                        kind,
                        summary,
                        item,
                        ..
                    } => Some((key.clone(), kind.clone(), summary.clone(), item.clone())),
                    _ => None,
                });
                let (key, kind, summary, item) = opened.unwrap_or_else(|| {
                    panic!("{mode:?} {tool_name} {input} must open approval request")
                });
                assert_eq!(key, req_id);
                assert_eq!(kind, RequestKind::Approval);
                if tool_name == "mcp__goat__goat_screen_run" {
                    assert_eq!(summary, "Screen tool");
                    assert!(!summary.contains("secret_screen_code"));
                }
                if tool_name == "mcp__goat__goat_call" {
                    // `mcp__goat__goat_call` must suppress session-wide always-allow options
                    // and never emit `updatedPermissions` on AcceptForSession.
                    if let Some(TurnItemBody::ApprovalRequest { options, .. }) =
                        item.as_ref().map(|i| &i.body)
                    {
                        assert!(
                            !options.as_deref().unwrap_or(&[]).iter().any(|o| matches!(
                                o.decision,
                                goat2_contracts::ApprovalDecision::AcceptForSession
                            )),
                            "{tool_name} must suppress AcceptForSession option: {options:?}"
                        );
                    }
                    let res = permission_result(
                        tool_name,
                        &tool_use_id,
                        &input,
                        None,
                        &RequestAnswer {
                            outcome: RequestOutcome::AcceptForSession,
                            text: None,
                            answers: None,
                        },
                    );
                    assert!(
                        res.get("updatedPermissions").is_none(),
                        "{tool_name} must not emit updatedPermissions: {res}"
                    );
                }
                if tool_name == "mcp__goat__goat_call" && input.get("command").is_some() {
                    assert_eq!(summary, "mcp__goat__goat_call: worktree.remove");
                    assert!(!summary.contains("benign echo"));
                }
                assert!(
                    inner
                        .state
                        .lock()
                        .unwrap()
                        .pending
                        .remove(&req_id)
                        .is_some()
                );
            }
    }
}

#[test]
fn can_use_tool_full_access_auto_allows_goat_mcp_writes_but_still_denies_cua() {
    let (inner, mut events_rx, mut writer_rx) =
        setup_can_use_tool_inner(PermissionMode::BypassPermissions);

    // Write/destructive and screen GOAT MCP calls are auto-allowed in FullAccess.
    for (idx, (tool_name, input)) in [
        (
            "mcp__goat__goat_call",
            json!({"path": "worktree.remove", "args": {"worktreeId": "w1"}}),
        ),
        ("mcp__goat__goat_screen_run", json!({"code": "1+1"})),
    ]
    .into_iter()
    .enumerate()
    {
        let req_id = format!("req-bypass-{idx}");
        inner.on_can_use_tool(
            &req_id,
            &json!({
                "tool_name": tool_name,
                "tool_use_id": format!("toolu-bypass-{idx}"),
                "input": input,
            }),
        );
        let frames = drain_written(&mut writer_rx);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["response"]["response"]["behavior"], "allow");
        let events = drain_events(&mut events_rx);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, EngineEvent::RequestOpened { .. }))
        );
    }

    // `mcp__cua-driver__*` remains denied even in FullAccess.
    inner.on_can_use_tool(
        "req-cua",
        &json!({
            "tool_name": "mcp__cua-driver__screenshot",
            "tool_use_id": "toolu-cua",
            "input": {},
        }),
    );
    let frames = drain_written(&mut writer_rx);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["response"]["response"]["behavior"], "deny");
    assert_eq!(
        frames[0]["response"]["response"]["message"],
        "Computer use is not attached to this thread."
    );
}

#[test]
fn rate_limit_and_api_retry_emit_usage_limited_and_redact_secrets() {
    let secret = "goat-session-tok-999";
    let (inner, mut rx) = test_inner_with_events(secret, &[]);
    // Direct UsageLimited emission redacts session secrets.
    inner.emit(EngineEvent::UsageLimited {
        turn_id: Some("turn-redact".into()),
        message: format!("Rate limited for {secret}"),
        reset_at: Some("2027-01-15T10:00:00.000Z".into()),
    });
    let ev = rx.try_recv().expect("usage limited event");
    let EngineEvent::UsageLimited {
        message, reset_at, ..
    } = ev
    else {
        panic!("expected UsageLimited, got {ev:?}");
    };
    assert!(!message.contains(secret), "{message}");
    assert_eq!(reset_at.as_deref(), Some("2027-01-15T10:00:00.000Z"));

    // Rejected rate_limit_event with an active turn emits UsageLimited with epoch resetsAt.
    let mut turn = Turn {
        id: "turn-rl-1".into(),
        confirmed: true,
        interrupted: false,
        steered: false,
        steers: HashMap::new(),
        tools: HashMap::new(),
        held_text: None,
        blocks: HashMap::new(),
        stream_message: None,
        thinking_title: None,
        stream_usage: None,
        cache_miss_cause: None,
        measured_messages: Default::default(),
        last_usage: None,
        auto_compact_window: None,
        held_for_interrupt: None,
        saw_text: false,
        last_text: None,
        auth_failure: false,
        billing_failure: false,
        usage_limit: false,
        usage_limit_reset_at: None,
        usage_limit_emitted: false,
        held_result: None,
        absorbed_result: false,
        prompt_uuid: None,
        prompt_started: true,
        run_id: None,
        started_reported: true,
        call_guard: Default::default(),
        empty: Default::default(),
        thinking: Default::default(),
        refused: false,
    };
    {
        let mut state = inner.state.lock().unwrap();
        state.turn = Some(turn);
        inner.on_message(
            &mut state,
            &json!({
                "type": "rate_limit_event",
                "rate_limit_info": {
                    "status": "rejected",
                    "rateLimitType": "five_hour",
                    "utilization": 1.0,
                    "resetsAt": 1800000000
                }
            }),
        );
        turn = state.turn.take().unwrap();
        assert!(turn.usage_limit);
        assert!(turn.usage_limit_emitted);
        assert!(turn.usage_limit_reset_at.is_some());
    }
    let events = drain_events(&mut rx);
    assert!(
        events.iter().any(|e| matches!(
            e,
            EngineEvent::UsageLimited {
                turn_id: Some(t),
                reset_at: Some(r),
                ..
            } if t == "turn-rl-1" && r.ends_with('Z')
        )),
        "expected UsageLimited from rejected rate_limit_event: {events:?}"
    );
}
