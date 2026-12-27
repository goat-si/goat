// Included by desk/tests.rs. Issue #5976: direct human turns (including `[Capability: Computer]`
// and accepted mid-run steers) on a Full Access `ThreadKind::User` thread originally launched
// remotely over Pen 2 must auto-admit CUA apps and foreground control without redundant
// `app_needs_approval` / `foreground_not_approved` prompts, while keeping every unattended,
// remote-agent, external-channel, non-FullAccess, Plan, excluded-app, and explicit-deny path
// fail-closed.
mod remote_launch_person_turn {
    use super::*;
    use crate::api::{Caller, McpHost, SurfaceResult, WsHost};
    use crate::core::actor::{Msg, NewInput};
    use crate::cua::engine::CuaAppEngine;
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use goat2_contracts::{
        EngineConfig, InputMode, LaunchLineage, LaunchLineageKind, LaunchLineageVia,
        ModelSelection, ProjectText, ProviderInstanceId, RuntimeMode,
    };
    use std::sync::Arc;

    const ADMITTED: &str = "computer_use_driver_missing";
    const ASKS: &str = "app_needs_approval";

    struct Harness {
        host: Host,
        codex: crate::engine::fake::FakeEngine,
        desk: Arc<HostDesk>,
        engine: CuaAppEngine,
        _dir: tempfile::TempDir,
    }

    impl Harness {
        async fn open() -> Self {
            use crate::core::HostOptions;
            use crate::engine::fake::{FakeEngine, FakeScript};
            use crate::stall::StallRecorder;
            use crate::store::LaneAStore;
            let dir = tempfile::tempdir().unwrap();
            let (store, _) = LaneAStore::open(dir.path()).unwrap();
            let desk = Arc::new(HostDesk::default());
            let mut opts = HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "token".into(),
                dir.path().display().to_string(),
            );
            opts.cua_desk = Some(desk.clone());
            opts.plan_mode_enabled = true;
            let codex = FakeEngine::new(FakeScript {
                auto_finish: false,
                ..FakeScript::default()
            });
            codex.set_supports_plan_mode(true);
            codex.set_probe(Ok(serde_json::from_value(serde_json::json!({
                "installed": true,
                "version": "1.0.0",
                "status": "ready",
                "auth": {"status": "authenticated", "type": "chatgpt"},
                "models": [],
                "checkedAt": "2026-12-14T00:00:00Z"
            }))
            .unwrap()));
            let host = Host::open(
                opts,
                Arc::new(store),
                Arc::new(codex.clone()),
                StallRecorder::open(dir.path()).unwrap(),
            )
            .unwrap();
            host.start(&[]).await.unwrap();
            host.command(Self::cmd(serde_json::json!({
                "type": "refresh_providers",
                "reqId": "r-prov-5976",
                "clientRequestId": "refresh-prov-5976"
            })))
            .await
            .unwrap();
            let engine = CuaAppEngine::new(None, None, desk.clone());
            Harness {
                host,
                codex,
                desk,
                engine,
                _dir: dir,
            }
        }

        fn cmd(v: serde_json::Value) -> crate::api::Command {
            serde_json::from_value(v).unwrap()
        }

        fn engine_cfg(&self, mode: RuntimeMode) -> EngineConfig {
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "m".into(),
                    options: None,
                },
                runtime_mode: mode,
                cwd: self._dir.path().display().to_string(),
            }
        }

        fn create_remote_launched_thread(
            &self,
            title: &str,
            kind: ThreadKind,
            via: LaunchLineageVia,
            origin_thread: &str,
            mode: RuntimeMode,
        ) -> ThreadId {
            crate::core::commands::create_thread(
                &self.host,
                None,
                crate::core::commands::NewThread {
                    kind,
                    title: title.into(),
                    bot_id: None,
                    parent: None,
                    launched_by: Some(LaunchLineage {
                        kind: LaunchLineageKind::Launch,
                        thread_id: ProjectText::parse(origin_thread).unwrap(),
                        environment_id: Some(ProjectText::parse("mbp-hub-device").unwrap()),
                        environment_label: Some("mbp-hub".into()),
                        thread_title: Some("Hub Coordinator".into()),
                        via: Some(via),
                        work_kind: None,
                        run_id: None,
                    }),
                    bot_work_kind: None,
                    side_chat_of: None,
                    engine: self.engine_cfg(mode),
                    project_id: None,
                },
            )
            .unwrap()
            .id
        }

        async fn remote_launch_input(&self, thread: &ThreadId, key: String) {
            crate::core::commands::ask(&self.host, thread, |tx| {
                Msg::Input(
                    NewInput {
                        caller_run: None,
                        from: InputSource::User,
                        created_by: Some(Actor::Agent),
                        sender_thread_id: None,
                        creation_source: Some(CreationSource::Mcp),
                        text: "initial remote launch task".into(),
                        attachments: Vec::new(),
                        context_records: Vec::new(),
                        mode: None,
                        client_request_id: key,
                        kind: None,
                        source: None,
                        request_hash: None,
                        target_boundary: None,
                        model_override: None,
                        quoted_message: None, trigger: None,
                    },
                    tx,
                )
            })
            .await
            .unwrap();
        }

        async fn remote_agent_send(&self, thread: &ThreadId, key: &str, mode: Option<InputMode>) {
            crate::core::commands::ask(&self.host, thread, |tx| {
                Msg::Input(
                    NewInput {
                        caller_run: None,
                        from: InputSource::System,
                        created_by: Some(Actor::Agent),
                        sender_thread_id: None,
                        creation_source: Some(CreationSource::Mcp),
                        text: "remote thread.send payload".into(),
                        attachments: Vec::new(),
                        context_records: Vec::new(),
                        mode,
                        client_request_id: key.to_owned(),
                        kind: None,
                        source: None,
                        request_hash: None,
                        target_boundary: None,
                        model_override: None,
                        quoted_message: None, trigger: None,
                    },
                    tx,
                )
            })
            .await
            .unwrap();
        }

        async fn pr_watch_wake(&self, thread: &ThreadId, key: &str, mode: Option<InputMode>) {
            crate::core::commands::ask(&self.host, thread, |tx| {
                Msg::Wake(
                    NewInput {
                        caller_run: None,
                        from: InputSource::System,
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        text: "PR checks updated".into(),
                        attachments: Vec::new(),
                        context_records: Vec::new(),
                        mode,
                        client_request_id: key.to_owned(),
                        kind: None,
                        source: None,
                        request_hash: None,
                        target_boundary: None,
                        model_override: None,
                        quoted_message: None, trigger: None,
                    },
                    tx,
                )
            })
            .await
            .unwrap();
        }

        async fn person_says(&self, thread: &ThreadId, key: &str, text: &str, mode: &str) {
            self.host
                .command(Self::cmd(serde_json::json!({
                    "type": "send_input",
                    "reqId": format!("in-{key}"),
                    "clientRequestId": key,
                    "threadId": thread,
                    "text": text,
                    "mode": mode
                })))
                .await
                .unwrap();
        }

        async fn caller(&self, thread: &ThreadId, not: Option<&RunId>) -> Caller {
            let host = self.host.clone();
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    if let Some(rt) = host.runtime_of(thread)
                        && let Some(run_id) = rt.active_run
                        && Some(&run_id) != not
                        && let Some(card) = host.store().card(thread)
                    {
                        let lines = host.store().read_after(thread, 0).unwrap();
                        if lines.iter().any(
                            |l| matches!(&l.event, LogEvent::RunStarted(s) if s.run_id == run_id),
                        ) {
                            return Caller {
                                thread_id: thread.clone(),
                                run_id,
                                process_generation: 1,
                                kind: card.kind,
                            };
                        }
                    }
                    // discipline-allow: test-fixed-sleep polling host state in test
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                let lines = self.host.store().read_after(thread, 0).unwrap();
                let tail: Vec<String> = lines
                    .iter()
                    .rev()
                    .take(12)
                    .map(|l| format!("{:?}", l.event).chars().take(200).collect())
                    .collect();
                panic!(
                    "no active run on {thread} (not {not:?}); runtime={:?}; tail={tail:#?}",
                    self.host.runtime_of(thread)
                )
            })
        }

        async fn until(&self, what: &str, mut ok: impl FnMut(&Host) -> bool) {
            let host = self.host.clone();
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    if ok(&host) {
                        return;
                    }
                    // discipline-allow: test-fixed-sleep polling host state in test
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
        }

        async fn finish(&self, thread: &ThreadId, caller: &Caller) {
            assert!(self.codex.finish_turn(thread, "done"), "finish {thread}");
            let run = caller.run_id.clone();
            self.until("run finished", |host| {
                host.runtime_of(thread)
                    .is_none_or(|rt| rt.active_run.as_ref() != Some(&run))
            })
            .await;
        }

        async fn steered(&self, thread: &ThreadId, run: &RunId, key: &str) {
            self.until("steer accepted", |host| {
                let lines = host.store().read_after(thread, 0).unwrap();
                let Some(id) = lines.iter().find_map(|l| match &l.event {
                    LogEvent::InputAccepted(i) if i.client_request_id == key => {
                        Some(i.input_id.clone())
                    }
                    _ => None,
                }) else {
                    return false;
                };
                lines.iter().any(|l| {
                    matches!(&l.event, LogEvent::InputDelivered(d)
                        if d.input_id == id
                            && &d.run_id == run
                            && d.outcome == goat2_contracts::DeliveryOutcome::Accepted)
                })
            })
            .await;
        }

        async fn launch_app_code(&self, caller: &Caller, bundle_id: &str) -> String {
            let ctx = AppCallCtx {
                binding_hints: crate::screen::ScreenBindingHints::default(),
                thread: caller.thread_id.clone(),
                run_id: caller.run_id.clone(),
                turn_id: "turn-1".into(),
                cell_id: "cell-1".into(),
                call_id: 1,
                binding: None,
                target_ref: None,
                limits: AppLimits::default(),
                secret_requests: None,
                deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            };
            self.engine
                .call(
                    ctx,
                    AppMethod::LaunchApp,
                    serde_json::json!({"bundle_id": bundle_id}),
                )
                .await
                .expect_err("no driver attached")
                .code()
                .to_owned()
        }

        async fn mcp_cua_apps(&self, caller: &Caller, app: &str) -> SurfaceResult {
            crate::mcp::extra_dispatch::handle_host(
                &self.host,
                caller,
                "computer_use.request",
                serde_json::json!({"purpose": "use desktop app", "apps": [app]}),
            )
            .await
            .unwrap()
        }

        async fn mcp_cua_foreground(&self, caller: &Caller) -> SurfaceResult {
            crate::mcp::extra_dispatch::handle_host(
                &self.host,
                caller,
                "computer_use.request",
                serde_json::json!({"purpose": "bring window to front", "foreground": true}),
            )
            .await
            .unwrap()
        }

        async fn mcp_cua_update(&self, caller: &Caller, app: &str) -> SurfaceResult {
            crate::mcp::extra_dispatch::handle_host(
                &self.host,
                caller,
                "computer_use.update",
                serde_json::json!({"apps": [app]}),
            )
            .await
            .unwrap()
        }

        async fn launch_local_child(&self, from: &Caller, title: &str) -> Caller {
            let res = McpHost::thread_launch(
                self.host.mcp(),
                from,
                serde_json::from_value(serde_json::json!({
                    "title": title,
                    "runtimeMode": "full-access",
                    "notifyOnCompletion": false,
                    "message": "check desktop app"
                }))
                .unwrap(),
            )
            .await;
            let child = match res {
                SurfaceResult::Ok { value, .. } => {
                    ThreadId::new(value["threadId"].as_str().expect("threadId"))
                }
                other => panic!("thread.launch {title} failed: {other:?}"),
            };
            self.caller(&child, None).await
        }
    }

    fn is_granted(result: &SurfaceResult) -> bool {
        matches!(result, SurfaceResult::Ok { value, .. } if value["granted"] == serde_json::json!(true))
    }

    fn is_updated(result: &SurfaceResult) -> bool {
        matches!(result, SurfaceResult::Ok { value, .. } if value["updated"] == serde_json::json!(true))
    }

    /// Issue #5976 primary flow: Pen-2-launched FullAccess thread -> unattended Turn 1 fails
    /// closed, PR-watch wake fails closed, direct human turn with `[Capability: Computer]` and
    /// concurrent PR-watch wake auto-admits apps & foreground with zero approval cards.
    #[tokio::test]
    async fn pen2_launched_full_access_thread_admits_direct_human_turns_and_blocks_unattended_runs()
    {
        let h = Harness::open().await;
        let tid = h.create_remote_launched_thread(
            "win-coord-5976",
            ThreadKind::User,
            LaunchLineageVia::ThreadLaunch,
            "thr_hub_origin_1",
            RuntimeMode::FullAccess,
        );
        // Thread-level local ancestry remains false (remote lineage is not local).
        assert!(!h.desk.full_access(&tid).await);

        // 1. Unattended Turn 1 (remote launch over Pen 2): MUST fail closed.
        h.remote_launch_input(&tid, format!("remote:{tid}:launch"))
            .await;
        let turn1 = h.caller(&tid, None).await;
        assert!(!h.desk.full_access_run(&tid, &turn1.run_id).await);
        assert_eq!(h.desk.active_run_full_access(&tid).await, Some(false));
        assert_eq!(h.launch_app_code(&turn1, "com.example.notepad").await, ASKS);
        assert!(matches!(
            h.mcp_cua_apps(&turn1, "com.example.notepad").await,
            SurfaceResult::NeedsHuman { .. }
        ));
        assert!(matches!(
            h.mcp_cua_foreground(&turn1).await,
            SurfaceResult::NeedsHuman { .. }
        ));
        // Local child spawned from unattended Turn 1 MUST also fail closed (checked via
        // `desk.full_access_run` before opening any child approval card that would forward a
        // `local-question` wake back onto `tid`).
        let child_from_t1 = h.launch_local_child(&turn1, "child-from-remote-t1").await;
        assert!(
            !h.desk
                .full_access_run(&child_from_t1.thread_id, &child_from_t1.run_id)
                .await
        );
        h.finish(&tid, &turn1).await;

        // 2. Unattended host System wake (background-wait takes the exact same `HOST_WAKE_SYSTEM_PREFIXES`
        //    path as `pr-watch:`, which needs a registered PR watch on the host): MUST fail closed.
        h.pr_watch_wake(&tid, "background-wait:checks:batch-1", None)
            .await;
        let pr_run = h.caller(&tid, Some(&turn1.run_id)).await;
        assert!(!h.desk.full_access_run(&tid, &pr_run.run_id).await);
        assert_eq!(
            h.launch_app_code(&pr_run, "com.example.notepad").await,
            ASKS
        );
        assert!(matches!(
            h.mcp_cua_foreground(&pr_run).await,
            SurfaceResult::NeedsHuman { .. }
        ));
        h.finish(&tid, &pr_run).await;

        // 3. Direct human turn with `[Capability: Computer]` attached: MUST auto-admit apps and
        //    foreground control with 0 approval cards.
        h.person_says(
            &tid,
            "human-turn-5976",
            "Inspect window [Capability: Computer; ref=capability_computer-use]",
            "followup",
        )
        .await;
        let human_run = h.caller(&tid, Some(&pr_run.run_id)).await;
        assert!(h.desk.full_access_run(&tid, &human_run.run_id).await);
        assert_eq!(h.desk.active_run_full_access(&tid).await, Some(true));
        assert_eq!(
            h.launch_app_code(&human_run, "com.example.notepad").await,
            ADMITTED
        );
        assert!(is_granted(
            &h.mcp_cua_apps(&human_run, "com.example.notepad").await
        ));
        assert!(is_granted(&h.mcp_cua_foreground(&human_run).await));
        assert!(is_updated(
            &h.mcp_cua_update(&human_run, "com.example.calc").await
        ));

        // 4. A host System wake steered into the person's run MUST NOT strip FullAccess authority.
        h.pr_watch_wake(
            &tid,
            "background-wait:checks:batch-2",
            Some(InputMode::Steer),
        )
        .await;
        h.steered(&tid, &human_run.run_id, "background-wait:checks:batch-2")
            .await;
        assert!(h.desk.full_access_run(&tid, &human_run.run_id).await);
        assert_eq!(
            h.launch_app_code(&human_run, "com.example.notepad").await,
            ADMITTED
        );
        assert!(is_granted(&h.mcp_cua_foreground(&human_run).await));

        // 5. Local child spawned from the direct human turn auto-admits, and revokes immediately
        //    if the Pen-2 thread is downgraded to ApprovalRequired.
        let child_from_human = h.launch_local_child(&human_run, "child-from-human").await;
        assert_eq!(
            h.launch_app_code(&child_from_human, "com.example.notepad")
                .await,
            ADMITTED
        );
        assert!(is_granted(&h.mcp_cua_foreground(&child_from_human).await));

        // 6. Excluded password manager stays hard-blocked even on the direct human turn.
        assert_eq!(
            h.launch_app_code(&human_run, "com.1password.1password")
                .await,
            "app_excluded"
        );

        // 7. Explicit same-run app Decline still beats FullAccess.
        h.desk
            .ask(&tid, &human_run.run_id, "com.example.denied")
            .await
            .unwrap();
        let deny_req = request_id(&tid, &human_run.run_id, "com.example.denied");
        h.host
            .command(Harness::cmd(serde_json::json!({
                "type": "resolve_request",
                "reqId": "res-deny-5976",
                "clientRequestId": "res-deny-5976",
                "threadId": tid,
                "requestId": deny_req,
                "outcome": "decline"
            })))
            .await
            .unwrap();
        assert_eq!(
            h.launch_app_code(&human_run, "com.example.denied").await,
            "app_denied"
        );

        // 8. Remote `thread.send` (`from: System`) steered into the person's active run MUST
        //    immediately revoke FullAccess CUA!
        h.remote_agent_send(
            &tid,
            "remote:mbp-hub:thr_hub_origin_1:send:call-1",
            Some(InputMode::Steer),
        )
        .await;
        h.steered(
            &tid,
            &human_run.run_id,
            "remote:mbp-hub:thr_hub_origin_1:send:call-1",
        )
        .await;
        assert!(!h.desk.full_access_run(&tid, &human_run.run_id).await);
        assert_eq!(h.desk.active_run_full_access(&tid).await, Some(false));
        assert_eq!(
            h.launch_app_code(&human_run, "com.example.notepad").await,
            ASKS
        );
        assert!(matches!(
            h.mcp_cua_foreground(&human_run).await,
            SurfaceResult::NeedsHuman { .. }
        ));

        // 9. Downgrading the Pen-2 thread to ApprovalRequired revokes its local child immediately.
        h.host
            .command(Harness::cmd(serde_json::json!({
                "type": "change_thread",
                "reqId": "downgrade-5976",
                "clientRequestId": "downgrade-5976",
                "threadId": tid,
                "runtimeMode": "approval-required"
            })))
            .await
            .unwrap();
        assert_eq!(
            h.launch_app_code(&child_from_human, "com.example.notepad")
                .await,
            ASKS
        );
        // Also verify `child_from_t1` returns `app_needs_approval` end-to-end.
        assert_eq!(
            h.launch_app_code(&child_from_t1, "com.example.notepad")
                .await,
            ASKS
        );
    }

    /// Mid-run human steer accepted into Turn 1 of a Pen-2-launched thread:
    /// - Before steer / while in flight: fails closed (and opens foreground card).
    /// - Child launched BEFORE steer: stays fail-closed even after steer is accepted.
    /// - After steer accepted: admits apps AND `computer_use.request({ foreground: true })` (even
    ///   over the previously opened foreground card) AND children launched AFTER the steer.
    #[tokio::test]
    async fn pen2_launched_turn1_midrun_person_steer_admits_after_acceptance_without_laundering() {
        let h = Harness::open().await;
        let tid = h.create_remote_launched_thread(
            "win-steer-5976",
            ThreadKind::User,
            LaunchLineageVia::ThreadLaunch,
            "thr_hub_origin_2",
            RuntimeMode::FullAccess,
        );
        h.remote_launch_input(
            &tid,
            "remote:mbp-hub-node:thr_hub_origin_2:launch:key-1".into(),
        )
        .await;
        let turn1 = h.caller(&tid, None).await;
        assert_eq!(h.launch_app_code(&turn1, "com.example.notepad").await, ASKS);
        // Open a foreground card while Turn 1 is still unattended.
        assert!(matches!(
            h.mcp_cua_foreground(&turn1).await,
            SurfaceResult::NeedsHuman { .. }
        ));
        let child_before = h.launch_local_child(&turn1, "child-before-steer").await;
        assert_eq!(
            h.launch_app_code(&child_before, "com.example.notepad")
                .await,
            ASKS
        );

        // Hold steer in flight -> must STILL fail closed until engine accepts it.
        let hold = h.codex.hold_steers();
        let send_task = tokio::spawn({
            let host = h.host.clone();
            let thread = tid.clone();
            async move {
                host.command(Harness::cmd(serde_json::json!({
                    "type": "send_input",
                    "reqId": "in-steer-5976",
                    "clientRequestId": "person-steer-5976",
                    "threadId": thread,
                    "text": "go ahead and use [Capability: Computer; ref=capability_computer-use]",
                    "mode": "steer"
                })))
                .await
            }
        });
        let run1 = turn1.run_id.clone();
        h.until("steer in flight", |host| {
            host.store()
                .read_after(&tid, 0)
                .unwrap()
                .iter()
                .any(|l| matches!(&l.event, LogEvent::InputSteering(s) if s.run_id == run1))
        })
        .await;
        assert_eq!(
            h.launch_app_code(&turn1, "com.example.notepad").await,
            ASKS,
            "in-flight person steer must not authorize Turn 1 yet"
        );
        hold.release();
        send_task.await.unwrap().unwrap();
        h.steered(&tid, &turn1.run_id, "person-steer-5976").await;

        // Now Turn 1 is person-driven: apps AND foreground (even over the open card!) admit.
        assert!(h.desk.full_access_run(&tid, &turn1.run_id).await);
        assert_eq!(
            h.launch_app_code(&turn1, "com.example.notepad").await,
            ADMITTED
        );
        assert!(
            is_granted(&h.mcp_cua_foreground(&turn1).await),
            "computer_use.request(foreground:true) must admit after accepted person steer even with an earlier open card"
        );

        // Child launched AFTER the person steer auto-admits; child launched BEFORE stays blocked.
        let child_after = h.launch_local_child(&turn1, "child-after-steer").await;
        assert_eq!(
            h.launch_app_code(&child_after, "com.example.notepad").await,
            ADMITTED
        );
        assert_eq!(
            h.launch_app_code(&child_before, "com.example.notepad")
                .await,
            ASKS,
            "later person steer must never launder a child launched before it"
        );
    }

    /// Negative security invariants for Pen-2-launched threads:
    /// - Remote launch from external channel (`thr_slack_...`, `thr_discord_...`, unlinked) fails
    ///   closed even on direct human turns (A-Gate R1 P1-1).
    /// - Remote `task.create` (`ThreadKind::Worker` / `LaunchLineageVia::DelegateTask`) fails
    ///   closed even on direct human turns.
    /// - Non-FullAccess (`ApprovalRequired`) and Plan mode fail closed even on direct human turns.
    #[tokio::test]
    async fn pen2_negative_boundaries_fail_closed_even_on_direct_human_turns() {
        let h = Harness::open().await;

        // 1. Remote launch originating from Slack / Discord / unlinked external channel.
        for (tag, origin) in [
            ("slack-origin", "thr_slack_c1_123"),
            ("discord-origin", "thr_discord_g1_456"),
            ("unlinked-origin", "thr_telegram_unlinked_789"),
        ] {
            let tid = h.create_remote_launched_thread(
                tag,
                ThreadKind::User,
                LaunchLineageVia::ThreadLaunch,
                origin,
                RuntimeMode::FullAccess,
            );
            h.person_says(&tid, &format!("p-{tag}"), "open app", "followup")
                .await;
            let caller = h.caller(&tid, None).await;
            assert!(
                !h.desk.full_access_run(&tid, &caller.run_id).await,
                "{tag} must fail closed"
            );
            assert_eq!(
                h.launch_app_code(&caller, "com.example.notepad").await,
                ASKS,
                "{tag} must ask"
            );
        }

        // 2. Remote `task.create` worker (`ThreadKind::Worker`, `DelegateTask`) AND
        //    `ThreadKind::User` with `DelegateTask` via: both fail closed.
        for (tag, kind, via) in [
            (
                "remote-task-worker",
                ThreadKind::Worker,
                LaunchLineageVia::DelegateTask,
            ),
            (
                "remote-delegate-user",
                ThreadKind::User,
                LaunchLineageVia::DelegateTask,
            ),
        ] {
            let tid = h.create_remote_launched_thread(
                tag,
                kind,
                via,
                "thr_hub_origin_task",
                RuntimeMode::FullAccess,
            );
            h.person_says(&tid, &format!("p-{tag}"), "open app", "followup")
                .await;
            let caller = h.caller(&tid, None).await;
            assert!(
                !h.desk.full_access_run(&tid, &caller.run_id).await,
                "{tag} must fail closed"
            );
            assert_eq!(
                h.launch_app_code(&caller, "com.example.notepad").await,
                ASKS
            );
        }

        // 3. Pen-2 thread in `ApprovalRequired` fails closed on direct human turn.
        let ar_tid = h.create_remote_launched_thread(
            "remote-ar",
            ThreadKind::User,
            LaunchLineageVia::ThreadLaunch,
            "thr_hub_ar",
            RuntimeMode::ApprovalRequired,
        );
        h.person_says(&ar_tid, "p-remote-ar", "open app", "followup")
            .await;
        let ar_caller = h.caller(&ar_tid, None).await;
        assert!(!h.desk.full_access_run(&ar_tid, &ar_caller.run_id).await);
        assert_eq!(
            h.launch_app_code(&ar_caller, "com.example.notepad").await,
            ASKS
        );
        assert!(matches!(
            h.mcp_cua_foreground(&ar_caller).await,
            SurfaceResult::NeedsHuman { .. }
        ));

        // 4. Pen-2 thread in Plan mode hard-refuses with `plan_mode_read_only`.
        let plan_tid = h.create_remote_launched_thread(
            "remote-plan",
            ThreadKind::User,
            LaunchLineageVia::ThreadLaunch,
            "thr_hub_plan",
            RuntimeMode::FullAccess,
        );
        h.host
            .command(Harness::cmd(serde_json::json!({
                "type": "change_thread",
                "reqId": "plan-5976",
                "clientRequestId": "plan-5976",
                "threadId": plan_tid,
                "interactionMode": "plan"
            })))
            .await
            .unwrap();
        h.person_says(&plan_tid, "p-remote-plan", "open app", "followup")
            .await;
        let plan_caller = h.caller(&plan_tid, None).await;
        assert!(!h.desk.full_access_run(&plan_tid, &plan_caller.run_id).await);
        assert_eq!(
            h.launch_app_code(&plan_caller, "com.example.notepad").await,
            "plan_mode_read_only"
        );

        // 5. Explicit same-run foreground Decline beats FullAccess even after an accepted
        //    mid-run person steer authorizes the run.
        let fg_deny_tid = h.create_remote_launched_thread(
            "remote-fg-deny",
            ThreadKind::User,
            LaunchLineageVia::ThreadLaunch,
            "thr_hub_fg_deny",
            RuntimeMode::FullAccess,
        );
        h.remote_launch_input(&fg_deny_tid, format!("remote:{fg_deny_tid}:launch"))
            .await;
        let fg_turn = h.caller(&fg_deny_tid, None).await;
        let fg_handoff_id = match h.mcp_cua_foreground(&fg_turn).await {
            SurfaceResult::NeedsHuman { handoff, .. } => handoff.handoff_id,
            other => {
                panic!("expected foreground approval card on unattended Turn 1, got {other:?}")
            }
        };
        h.host
            .command(Harness::cmd(serde_json::json!({
                "type": "resolve_request",
                "reqId": "res-fg-deny-5976",
                "clientRequestId": "res-fg-deny-5976",
                "threadId": fg_deny_tid,
                "requestId": fg_handoff_id,
                "outcome": "decline"
            })))
            .await
            .unwrap();
        h.person_says(
            &fg_deny_tid,
            "person-steer-fg-deny",
            "continue anyway",
            "steer",
        )
        .await;
        h.steered(&fg_deny_tid, &fg_turn.run_id, "person-steer-fg-deny")
            .await;
        assert!(h.desk.full_access_run(&fg_deny_tid, &fg_turn.run_id).await);
        assert!(
            h.desk
                .foreground_denied(&fg_deny_tid, &fg_turn.run_id)
                .await
        );
        assert!(
            matches!(
                h.mcp_cua_foreground(&fg_turn).await,
                SurfaceResult::Error { ref error, .. } if error.reason == "foreground_denied"
            ),
            "explicit foreground decline must keep beating FullAccess even after accepted person steer"
        );
    }

    /// Owner 2026-12-18: the approval gates full-access lifts (bot.write, terminal grants) follow
    /// the same provenance as full-access computer use: the unattended turn of a Pen 2 launch
    /// still asks a person, while a turn the person typed on the same thread runs directly.
    #[tokio::test]
    async fn full_access_lifted_gates_follow_person_provenance() {
        let h = Harness::open().await;
        let tid = h.create_remote_launched_thread(
            "lifted-gates",
            ThreadKind::User,
            LaunchLineageVia::ThreadLaunch,
            "thr_hub_origin_lifted",
            RuntimeMode::FullAccess,
        );
        let wait = std::time::Duration::ZERO;
        let read = crate::grants::Grant::TerminalRead;

        // 1. Unattended Turn 1 (remote launch over Pen 2): both gates ask.
        h.remote_launch_input(&tid, format!("remote:{tid}:launch"))
            .await;
        let turn1 = h.caller(&tid, None).await;
        assert!(!crate::grants::full_access_person_run(&h.host, &turn1).await);
        assert!(matches!(
            crate::control::gate::authorize_control_write(
                &h.host,
                &turn1,
                "bot.create",
                Some("lifted-digest-1")
            )
            .await,
            Err(SurfaceResult::NeedsHuman { .. })
        ));
        assert!(matches!(
            h.host
                .require_grant_with_timeout(&turn1, read, "terminal.read", wait)
                .await,
            Err(SurfaceResult::NeedsHuman { .. })
        ));
        h.finish(&tid, &turn1).await;

        // 2. A turn the person typed: both gates run directly with no new card.
        h.person_says(&tid, "human-lifted", "check the bots", "followup")
            .await;
        let human = h.caller(&tid, Some(&turn1.run_id)).await;
        assert!(crate::grants::full_access_person_run(&h.host, &human).await);
        let open_before = h.host.store().fold(&tid).unwrap().open_requests.len();
        crate::control::gate::authorize_control_write(
            &h.host,
            &human,
            "bot.create",
            Some("lifted-digest-2"),
        )
        .await
        .expect("bot.create runs directly on the person's full-access turn");
        assert!(
            h.host
                .require_grant_with_timeout(&human, read, "terminal.read", wait)
                .await
                .is_ok()
        );
        assert_eq!(
            h.host.store().fold(&tid).unwrap().open_requests.len(),
            open_before,
            "no new approval card on the person's turn"
        );
    }

    include!("full_access_app_tests.rs");
}
