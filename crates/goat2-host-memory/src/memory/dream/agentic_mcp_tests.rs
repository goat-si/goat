use super::*;
use crate::memory::dream::*;
use crate::memory::service::MemoryService;
use goat2_contracts::*;
use goat2_engine_api::*;

fn approval_item(id: &str, kind: ProviderRequestKind, prompt: &str) -> TurnItem {
    let options = (kind == ProviderRequestKind::Permission).then(Vec::<ApprovalOption>::new);
    TurnItem {
        id: goat2_contracts::ItemId::new(id),
        thread_id: ThreadId::new("dream-test"),
        run_id: None,
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: TurnItemStatus::Running,
        title: None,
        started_at: None,
        completed_at: None,
        updated_at: "2026-12-12T00:00:00Z".to_owned(),
        body: TurnItemBody::ApprovalRequest {
            request_id: RequestId::new("r1"),
            request_kind: kind,
            prompt: Some(prompt.to_owned()),
            reason: None,
            options,
            exact: false,
        },
    }
}

#[test]
fn permission_firewall_accepts_only_four_memory_mcp_tools() {
    let perm = |p: &str| approval_item("i1", ProviderRequestKind::Permission, p);
    let cmd = |p: &str| approval_item("i2", ProviderRequestKind::Command, p);

    for tool in [
        "mcp__goat__memory_read",
        "goat:memory_edit",
        "memory_edit",
        "mcp:goat:memory_search",
        "goat: memory_list",
    ] {
        assert!(
            is_allowed_dream_permission_request(&RequestKind::Approval, tool, Some(&perm(tool))),
            "allowed tool rejected: {tool}"
        );
    }
    for (summary, item) in [
        ("memory_delete", Some(perm("memory_delete"))),
        ("memory_patch", Some(perm("memory_patch"))),
        (
            "memory_edit: entities/goat.md",
            Some(perm("memory_edit: entities/goat.md")),
        ),
        ("bash: rm -rf /", Some(cmd("memory_read"))),
        (
            "mcp__goat__goat_call: terminal.write",
            Some(perm("mcp__goat__goat_call")),
        ),
        // Command requests are NEVER allowed even if their prompt mimics a memory tool name.
        (
            "mcp__goat__memory_read",
            Some(cmd("mcp__goat__memory_read")),
        ),
    ] {
        assert!(
            !is_allowed_dream_permission_request(&RequestKind::Approval, summary, item.as_ref()),
            "forbidden request allowed: {summary}"
        );
    }
    assert!(!is_allowed_dream_permission_request(
        &RequestKind::Question,
        "memory_read",
        None
    ));
}

#[tokio::test]
async fn ephemeral_mcp_server_enforces_bearer_auth_and_exposes_four_memory_tools() {
    let dir = tempfile::tempdir().unwrap();
    let svc = crate::memory::service::MemoryService::open(
        dir.path().to_path_buf(),
        "dev-mcp-test".to_owned(),
        true,
        false,
    )
    .unwrap();
    std::fs::create_dir_all(svc.memory_root().join("entities")).unwrap();
    std::fs::write(
        svc.memory_root().join("entities/goat.md"),
        "# GOAT\n\n## Current\n- Uses Rust.\n\n## History\n- [2026-11-01] Started.\n",
    )
    .unwrap();

    let bounds = AgenticDreamBounds::default();
    let sandbox = Arc::new(DreamMemorySandbox::new(svc, Vec::new(), &bounds));
    let handle = spawn_ephemeral_dream_mcp_server(Arc::clone(&sandbox))
        .await
        .unwrap();
    let client = reqwest::Client::new();
    let post = |auth: Option<&str>, body: Value| {
        let mut req = client
            .post(&handle.endpoint.url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(body.to_string());
        if let Some(tok) = auth {
            req = req.header("authorization", format!("Bearer {tok}"));
        }
        req.send()
    };

    let list_body = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}});
    assert_eq!(
        post(None, list_body.clone()).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post(Some("wrong-token"), list_body).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let tok = handle.endpoint.bearer_token.as_str();
    let list_resp = post(
        Some(tok),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    )
    .await
    .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json: Value = list_resp.json().await.unwrap();
    let tool_names: Vec<&str> = list_json["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(
        tool_names,
        vec!["memory_list", "memory_read", "memory_search", "memory_edit"]
    );

    let edit_body = json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {
            "name": "memory_edit",
            "arguments": {
                "path": "entities/goat.md",
                "content": "# GOAT\n\n## Current\n- Uses Rust.\n- [2026-12-12] Uses pnpm for web.\n\n## History\n- [2026-11-01] Started.\n",
                "summary": "Added pnpm fact"
            }
        }
    });
    let edit_resp = post(Some(tok), edit_body).await.unwrap();
    assert_eq!(edit_resp.status(), StatusCode::OK);
    let edit_json: Value = edit_resp.json().await.unwrap();
    assert_ne!(edit_json["result"]["isError"], json!(true), "{edit_json}");

    let staged = sandbox.snapshot_staged_edits();
    let edit = staged
        .iter()
        .find(|e| e.path == "entities/goat.md")
        .expect("staged");
    assert!(edit.new_content.contains("Uses pnpm for web"));
}

type HandleRes = Result<EngineHandle, EngineError>;
type EvTx = tokio::sync::mpsc::UnboundedSender<EngineEvent>;
struct FakeSess(Option<EngineEvent>, bool, EvTx);
#[async_trait::async_trait]
impl EngineSession for FakeSess {
    async fn start_turn(&self, _: Vec<EngineInput>, _: &TurnSettings) -> TurnStartResult {
        if let Some(e) = &self.0 {
            let _ = self.2.send(e.clone());
        }
        TurnStartResult::Accepted {
            turn_id: "t1".into(),
        }
    }
    async fn steer(&self, _: &str, _: Vec<EngineInput>) -> SteerResult {
        unreachable!()
    }
    async fn interrupt(&self, _: &str) -> Result<(), EngineError> {
        Ok(())
    }
    async fn answer_request(&self, _: &str, _: RequestAnswer) -> Result<(), EngineError> {
        Ok(())
    }
    async fn shutdown(&self) {
        if self.1 {
            std::future::pending::<()>().await;
        }
    }
}
struct FakeFac(Option<EngineEvent>, bool);
#[async_trait::async_trait]
impl EngineFactory for FakeFac {
    fn supports_strict_mcp_session(&self) -> bool {
        true
    }
    async fn start(&self, _: SessionSpec) -> HandleRes {
        let (tx, events) = tokio::sync::mpsc::unbounded_channel();
        let engine_ref = EngineRef {
            driver: EngineDriver::ClaudeAgent,
            id: "fake".into(),
        };
        Ok(EngineHandle {
            session: Box::new(FakeSess(self.0.clone(), self.1, tx)),
            events,
            engine_ref,
        })
    }
    async fn start_strict_mcp_session(&self, s: SessionSpec, _: Vec<String>) -> HandleRes {
        self.start(s).await
    }
    fn capabilities(&self) -> ProviderCapabilities {
        unreachable!()
    }
}
impl DreamProviderPool for FakeFac {
    fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
        let model = DreamModelDescriptor {
            id: "claude-haiku-5-5".into(),
            ..Default::default()
        };
        vec![DreamProviderCandidate {
            provider_instance_id: "claudeAgent".into(),
            driver_kind: "claudeAgent".into(),
            authenticated: true,
            ready: true,
            supports_tool_disabled_isolation: true,
            supports_agentic_sandbox: true,
            models: vec![model],
        }]
    }
}
#[tokio::test(start_paused = true)]
async fn agentic_mcp_tracks_tokens_bounds_shutdown_and_idle_stall() {
    let mut t = AgenticTokenTracker::default();
    let u = |n: u64, o: u64, c: bool| {
        let cost = c.then(|| json!({"amount": 0.01, "currency": "USD"}));
        let v = json!({"usedTokens": n, "inputTokens": n, "outputTokens": o, "cost": cost});
        serde_json::from_value(v).unwrap()
    };
    // Claude message_start -> message_delta -> on_result must not double-count input.
    assert!(!t.record(&u(120_000, 5, false)) && !t.record(&u(120_000, 500, false)));
    assert!(!t.record(&u(120_000, 500, true)));
    assert_eq!(
        (t.input_tokens, t.output_tokens),
        (Some(120_000), Some(500))
    );
    assert!(t.record(&u(140_000, 10, false)));
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev", true, false).unwrap();
    svc.dream_engine()
        .set_provider_pool(Arc::new(FakeFac(None, false)));
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("claudeAgent"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let mk = |idle_secs: u64| {
        let bounds = AgenticDreamBounds {
            idle_timeout: Duration::from_secs(idle_secs),
            ..AgenticDreamBounds::default()
        };
        AgenticDreamRequest {
            run_id: "dream-test".into(),
            tier: DreamExecutionTier::Tier2PinnedOverride {
                provider_instance_id: "claudeAgent".into(),
                model_id: "claude-haiku-5-5".into(),
            },
            pinned_options: None,
            today: "2027-01-02".into(),
            sandbox: Arc::new(DreamMemorySandbox::new(Arc::clone(&svc), vec![], &bounds)),
            bounds,
            entries: vec![],
            user_l1_chars: 0,
            rules_l1_chars: 0,
            cleanup_migration_mode: false,
            cleanup_flagged_pages: vec![],
            compaction_targets: CompactionTargets::default(),
            cancel_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            cancel_notify: Arc::new(tokio::sync::Notify::new()),
        }
    };
    let req_s = mk(75);
    let p = "entities/goat.md".to_owned();
    let body = "# GOAT\n\n## Current\n- Ok.\n".to_owned();
    req_s.sandbox.propose_edit(p, body, None).await.unwrap();
    let outcome = TurnOutcome::Done;
    let done = Some(EngineEvent::TurnFinished {
        turn_id: "t1".into(),
        outcome,
    });
    let run = |ev, hang, req| {
        let f = Arc::new(FakeFac(ev, hang));
        let fut = run_agentic_dream_with_factory(f, target.clone(), req);
        tokio::time::timeout(Duration::from_secs(30), fut)
    };
    let out = run(done, true, req_s).await.unwrap().unwrap();
    assert_eq!(out.staged_edits.len(), 1);
    let err = run(None, false, mk(15)).await.unwrap().unwrap_err();
    assert!(
        matches!(err, DreamSemanticError::ModelFailure { reason } if reason == "agentic_idle_timeout")
    );
}
