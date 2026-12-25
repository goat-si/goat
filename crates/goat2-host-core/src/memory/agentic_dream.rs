//! End-to-end host integration test for sandboxed multi-turn Agentic Dreaming.

#[cfg(test)]
mod tests {
    use goat2_contracts::{
        EngineDriver, EngineRef, MemoryDreamStatus, ProviderCapabilities, ProviderProbeResult,
        ProviderRequestKind, RequestId, RequestKind, RequestOutcome, RuntimeMode, ThreadId,
        TurnItem, TurnItemBody, TurnItemStatus,
    };
    use goat2_engine_api::{
        EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession,
        McpEndpoint, ProviderTarget, RequestAnswer, SessionSpec, TurnOutcome, TurnSettings,
        TurnStartResult,
    };
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;
    use tokio::sync::mpsc;

    fn test_turn_item(id: &str, body: TurnItemBody) -> TurnItem {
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
            body,
        }
    }

    struct FakeAgenticDreamSession {
        mcp: McpEndpoint,
        events_tx: mpsc::UnboundedSender<EngineEvent>,
        answers: Arc<Mutex<Vec<(String, RequestOutcome)>>>,
        shutdown_called: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait::async_trait]
    impl EngineSession for FakeAgenticDreamSession {
        async fn start_turn(
            &self,
            _inputs: Vec<EngineInput>,
            _settings: &TurnSettings,
        ) -> TurnStartResult {
            let mcp = self.mcp.clone();
            let tx = self.events_tx.clone();
            tokio::spawn(async move {
                let _ = tx.send(EngineEvent::RequestOpened {
                    turn_id: "t-dream".into(),
                    key: "req-shell".into(),
                    item_id: None,
                    kind: RequestKind::Approval,
                    summary: "bash: cat /etc/passwd".into(),
                    item: Some(Box::new(test_turn_item(
                        "cmd-1",
                        TurnItemBody::ApprovalRequest {
                            request_id: RequestId::new("r-cmd"),
                            request_kind: ProviderRequestKind::Command,
                            prompt: Some("cat /etc/passwd".into()),
                            reason: None,
                            options: None,
                            exact: false,
                        },
                    ))),
                });
                let _ = tx.send(EngineEvent::RequestOpened {
                    turn_id: "t-dream".into(),
                    key: "req-mem".into(),
                    item_id: None,
                    kind: RequestKind::Approval,
                    summary: "mcp__goat__memory_edit".into(),
                    item: Some(Box::new(test_turn_item(
                        "mem-1",
                        TurnItemBody::ApprovalRequest {
                            request_id: RequestId::new("r-mem"),
                            request_kind: ProviderRequestKind::Permission,
                            prompt: Some("mcp__goat__memory_edit".into()),
                            reason: None,
                            options: None,
                            exact: false,
                        },
                    ))),
                });

                let client = reqwest::Client::new();
                let _ = client
                    .post(&mcp.url)
                    .header("authorization", format!("Bearer {}", mcp.bearer_token))
                    .header("content-type", "application/json")
                    .header("accept", "application/json, text/event-stream")
                    .body(
                        json!({
                            "jsonrpc": "2.0",
                            "id": 10,
                            "method": "tools/call",
                            "params": {
                                "name": "memory_edit",
                                "arguments": {
                                    "path": "entities/goat-agentic.md",
                                    "content": "# GOAT Agentic\n\n## Current\n- [2026-12-12] Dreaming runs via sandboxed MCP agent (thread:t-e2e).\n",
                                    "summary": "Consolidated from episodic via MCP"
                                }
                            }
                        })
                        .to_string(),
                    )
                    .send()
                    .await;

                let _ = tx.send(EngineEvent::TurnFinished {
                    turn_id: "t-dream".into(),
                    outcome: TurnOutcome::Done,
                });
            });
            TurnStartResult::Accepted {
                turn_id: "t-dream".into(),
            }
        }

        async fn steer(
            &self,
            _turn_id: &str,
            _inputs: Vec<EngineInput>,
        ) -> goat2_engine_api::SteerResult {
            goat2_engine_api::SteerResult::Declined {
                reason: "unused".into(),
            }
        }

        async fn interrupt(&self, _turn_id: &str) -> Result<(), EngineError> {
            Ok(())
        }

        async fn answer_request(
            &self,
            key: &str,
            answer: RequestAnswer,
        ) -> Result<(), EngineError> {
            self.answers
                .lock()
                .unwrap()
                .push((key.to_owned(), answer.outcome));
            Ok(())
        }

        async fn shutdown(&self) {
            self.shutdown_called.store(true, Ordering::SeqCst);
        }
    }

    struct FakeCodexLunaFactory {
        revoke_on_start: Mutex<Option<Arc<crate::memory::MemoryService>>>,
        only_model: Option<&'static str>,
        started_specs: Mutex<Vec<SessionSpec>>,
        answers: Arc<Mutex<Vec<(String, RequestOutcome)>>>,
        shutdown_called: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait::async_trait]
    impl EngineFactory for FakeCodexLunaFactory {
        async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
            let mcp = spec.mcp.clone();
            self.started_specs.lock().unwrap().push(spec);
            let (tx, rx) = mpsc::unbounded_channel();
            Ok(EngineHandle {
                session: Box::new(FakeAgenticDreamSession {
                    mcp,
                    events_tx: tx,
                    answers: Arc::clone(&self.answers),
                    shutdown_called: Arc::clone(&self.shutdown_called),
                }),
                events: rx,
                engine_ref: EngineRef {
                    driver: EngineDriver::Codex,
                    id: "codex-dream-ref".to_owned(),
                },
            })
        }

        fn supports_strict_mcp_session(&self) -> bool {
            true
        }

        async fn start_strict_mcp_session(
            &self,
            spec: SessionSpec,
            allowed_goat_mcp_tools: Vec<String>,
        ) -> Result<EngineHandle, EngineError> {
            assert_eq!(
                allowed_goat_mcp_tools,
                vec!["memory_list", "memory_read", "memory_search", "memory_edit"]
            );
            if let Some(memory) = self.revoke_on_start.lock().unwrap().take() {
                memory.sync_dream_authorized_providers(&["!*".into()]);
            }
            self.start(spec).await
        }

        fn capabilities(&self) -> ProviderCapabilities {
            crate::engine::codex::codex_capabilities()
        }

        async fn probe_instance(
            &self,
            _: &ProviderTarget,
        ) -> Result<ProviderProbeResult, EngineError> {
            let mut probe: ProviderProbeResult = serde_json::from_value(json!({
                "installed": true,
                "version": null,
                "status": "ready",
                "auth": { "status": "authenticated" },
                "models": [
                    { "slug": "gpt-6-luna", "name": "GPT-6 Luna", "isCustom": false, "supportsTextGeneration": true },
                    { "slug": "gpt-6.1-terra", "name": "GPT-6.1 Terra", "isCustom": false, "supportsTextGeneration": true }
                ],
                "checkedAt": chrono::Utc::now().to_rfc3339()
            }))
            .unwrap();
            if let Some(model) = self.only_model {
                if model == "stale-chat" {
                    probe.catalog_fetched_at = Some("2001-01-01T00:00:00Z".into());
                }
                probe.models.truncate(1);
                probe.models[0].slug = model.to_owned();
            }
            Ok(probe)
        }
    }

    #[tokio::test]
    async fn host_agentic_dream_runs_codex_gpt6_luna_with_sandboxed_mcp_and_permission_firewall() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();

        let answers = Arc::new(Mutex::new(Vec::new()));
        let shutdown_called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let codex_factory = Arc::new(FakeCodexLunaFactory {
            revoke_on_start: Mutex::default(),
            only_model: None,
            started_specs: Mutex::new(Vec::new()),
            answers: Arc::clone(&answers),
            shutdown_called: Arc::clone(&shutdown_called),
        });
        let factories = [(
            "codex".to_owned(),
            codex_factory.clone() as Arc<dyn EngineFactory>,
        )]
        .into_iter()
        .collect();

        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let opts = crate::core::HostOptions::new(
            data.clone(),
            1,
            "test".into(),
            data.to_string_lossy().into_owned(),
        );
        let host = crate::core::Host::open_with_factories(
            opts,
            Arc::new(store),
            factories,
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();

        host.start_memory_v2_subsystems();
        host.inner.providers.refresh(&host, None).await.unwrap();

        let memory = host.inner.secrets.memory().clone();
        memory
            .dream_engine()
            .model_consent_store()
            .grant_provider_egress("codex")
            .unwrap();
        let ep_dir = memory.memory_root().join("episodic/2026-12-12");
        std::fs::create_dir_all(&ep_dir).unwrap();
        std::fs::write(
            ep_dir.join("dev.md"),
            "# Episodic Log — 2026-12-12 (device: dev)\n\n\
             ## 10:00 UTC · thread:t-e2e\n\
             <!-- e:01JAGENTICHOST00000000001 src:user observed:2026-12-12 scope:shared -->\n\
             - GOAT Dreaming runs via a sandboxed multi-turn MCP agent.\n",
        )
        .unwrap();

        let outcome = memory
            .dream_engine()
            .run_transactional_dream(
                &memory,
                chrono::Utc::now(),
                &crate::memory::dream::TransactionalDreamOptions {
                    force: true,
                    require_l1_approval: false,
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        assert_eq!(outcome.report.status, MemoryDreamStatus::Completed);
        assert_eq!(outcome.report.executed_tier.as_deref(), Some("agentic"));
        assert_eq!(
            outcome.report.resolved_model.as_deref(),
            Some("codex/gpt-6-luna")
        );
        assert!(
            memory
                .memory_root()
                .join("entities/goat-agentic.md")
                .exists(),
            "agentic MCP edit must commit to memory root"
        );
        assert!(
            shutdown_called.load(Ordering::SeqCst),
            "ephemeral dreaming engine session must always shut down"
        );

        {
            let specs = codex_factory.started_specs.lock().unwrap();
            assert_eq!(specs.len(), 1);
            assert_eq!(specs[0].engine.model_selection.model, "gpt-6-luna");
            assert_eq!(specs[0].engine.runtime_mode, RuntimeMode::ApprovalRequired);
            assert_ne!(
                specs[0].engine.cwd,
                memory.memory_root().to_string_lossy(),
                "cwd must be empty scratch dir, never memory_root"
            );
            assert!(specs[0].external_mcp_servers.is_empty());
            assert_eq!(specs[0].native_subagent_limit, Some(0));
        }

        {
            let recorded = answers.lock().unwrap();
            assert!(
                recorded
                    .iter()
                    .any(|(k, o)| k == "req-shell" && *o == RequestOutcome::Decline),
                "shell command request must be Declined: {recorded:?}"
            );
            assert!(
                recorded
                    .iter()
                    .any(|(k, o)| k == "req-mem" && *o == RequestOutcome::Accept),
                "memory_edit permission request must be Accepted: {recorded:?}"
            );
        }

        host.shutdown().await;
    }

    #[tokio::test]
    async fn unrelated_update_settings_does_not_clobber_hydrated_deterministic_dream_policy() {
        use crate::api::WsHost;

        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let dream_dir = data.join("memory/.dream");
        std::fs::create_dir_all(&dream_dir).unwrap();
        // Pre-seed persisted DeterministicOnly policy while HostSettings keeps default Auto.
        std::fs::write(
            dream_dir.join("model_policy.json"),
            serde_json::to_vec(&crate::memory::dream::DreamModelConsentConfig {
                policy: crate::memory::dream::DreamModelPolicy::DeterministicOnly,
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();

        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let opts = crate::core::HostOptions::new(
            data.clone(),
            1,
            "test".into(),
            data.to_string_lossy().into_owned(),
        );
        let host = crate::core::Host::open_with_factories(
            opts,
            Arc::new(store),
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();

        assert_eq!(
            host.inner.secrets.memory().dream_model_config().mode,
            goat2_contracts::MemoryDreamModelMode::DeterministicOnly,
            "startup hydration must preserve persisted DeterministicOnly policy"
        );

        // Unrelated UpdateSettings (memoryDreamModel omitted) must NOT reset dream_model to Auto.
        let cmd: goat2_contracts::ClientFrame = serde_json::from_value(json!({
            "type": "update_settings",
            "reqId": "req-unrelated",
            "clientRequestId": "cr-unrelated",
            "memorySemanticEnabled": false
        }))
        .unwrap();
        let reply = host.command(cmd).await;
        assert!(reply.is_ok(), "unexpected reply: {reply:?}");
        assert_eq!(
            host.inner.secrets.memory().dream_model_config().mode,
            goat2_contracts::MemoryDreamModelMode::DeterministicOnly,
            "unrelated UpdateSettings must not clobber DeterministicOnly policy"
        );

        // Explicit UpdateSettings with memoryDreamModel: auto DOES switch it.
        let cmd2: goat2_contracts::ClientFrame = serde_json::from_value(json!({
            "type": "update_settings",
            "reqId": "req-explicit",
            "clientRequestId": "cr-explicit",
            "memoryDreamModel": { "mode": "auto" }
        }))
        .unwrap();
        let reply2 = host.command(cmd2).await;
        assert!(reply2.is_ok(), "unexpected reply: {reply2:?}");
        assert_eq!(
            host.inner.secrets.memory().dream_model_config().mode,
            goat2_contracts::MemoryDreamModelMode::Auto
        );

        host.shutdown().await;
    }

    async fn cold_hub(driver: &str, stale: bool, revoke: bool) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().to_path_buf();
        let factory = Arc::new(FakeCodexLunaFactory {
            revoke_on_start: Mutex::default(),
            only_model: Some(if stale { "stale-chat" } else { "live-chat-v42" }),
            started_specs: Mutex::default(),
            answers: Arc::default(),
            shutdown_called: Arc::default(),
        });
        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let host = crate::core::Host::open_with_factories(
            crate::core::HostOptions::new(
                data.clone(),
                1,
                "test".into(),
                data.to_string_lossy().into_owned(),
            ),
            Arc::new(store),
            [(driver.to_owned(), factory.clone() as Arc<dyn EngineFactory>)]
                .into_iter()
                .collect(),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.start_memory_v2_subsystems();
        let memory = host.inner.secrets.memory().clone();
        if revoke {
            *factory.revoke_on_start.lock().unwrap() = Some(memory.clone());
        }
        if stale {
            host.inner.providers.refresh(&host, None).await.unwrap();
        }
        let ep = memory.memory_root().join("episodic/2026-12-12");
        std::fs::create_dir_all(&ep).unwrap();
        std::fs::write(ep.join("dev.md"), "# Episodic Log — 2026-12-12 (device: dev)\n\n## 10:00 UTC · thread:t-e2e\n<!-- e:01JAGENTICHOST00000000001 src:user observed:2026-12-12 scope:shared -->\n- GOAT Dreaming runs via a sandboxed multi-turn MCP agent.\n").unwrap();
        let out = memory
            .run_transactional_dream_now(crate::memory::dream::TransactionalDreamOptions {
                force: true,
                ..Default::default()
            })
            .await
            .unwrap();
        host.shutdown().await;
        if revoke {
            assert!(factory.shutdown_called.load(Ordering::SeqCst));
            assert_eq!(factory.started_specs.lock().unwrap().len(), 1);
            assert!(
                factory.answers.lock().unwrap().is_empty(),
                "revoked prompt reached start_turn"
            );
            assert!(
                !memory
                    .memory_root()
                    .join("entities/goat-agentic.md")
                    .exists()
            );
            return;
        }
        if stale {
            assert!(factory.started_specs.lock().unwrap().is_empty());
            assert_eq!(
                out.report.status,
                goat2_contracts::MemoryDreamStatus::Failed
            );
            assert_eq!(out.executed_mode, "agentic");
            assert_eq!(out.entries_consumed, 0);
            return;
        }
        assert_eq!(
            out.resolved_model,
            Some(format!("{driver}/live-chat-v42")),
            "{:?}",
            out.fallback_reason
        );
        assert_eq!(out.entries_consumed, 1);
        assert_eq!(factory.started_specs.lock().unwrap().len(), 1);
        assert!(
            memory
                .memory_root()
                .join("entities/goat-agentic.md")
                .is_file()
        );
        assert!(factory.shutdown_called.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn cold_hub_codex() {
        cold_hub("codex", false, false).await;
    }
    #[tokio::test]
    async fn cold_hub_antigravity() {
        cold_hub("antigravity", false, false).await;
    }
    #[tokio::test]
    async fn cold_hub_claude() {
        cold_hub("claudeAgent", false, false).await;
    }
    #[tokio::test]
    async fn cold_hub_stale_catalog_survives_refresh() {
        cold_hub("codex", true, false).await;
    }
    #[tokio::test]
    async fn live_denial_after_strict_start_stops_before_prompt() {
        cold_hub("codex", false, true).await;
    }
}
