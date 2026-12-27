// Included by desk/tests.rs. Live coordinator bugs (2026-12-10): a remote report / PR watch wake
// next to a person's message stripped a FullAccess run of foreground computer use, and an open
// "Allow GOAT foreground computer use?" card was dismissed when a report woke the thread.
mod wake_lifecycle {
    use super::*;
    use crate::api::WsHost;
    use goat2_contracts::InputMode;

    struct WakeHarness {
        host: Host,
        codex: crate::engine::fake::FakeEngine,
        _dir: tempfile::TempDir,
    }

    impl WakeHarness {
        async fn open() -> Self {
            use crate::core::HostOptions;
            use crate::engine::fake::{FakeEngine, FakeScript};
            use crate::stall::StallRecorder;
            use crate::store::LaneAStore;
            use std::sync::Arc;
            let dir = tempfile::tempdir().unwrap();
            let (store, _) = LaneAStore::open(dir.path()).unwrap();
            let desk = Arc::new(HostDesk::default());
            let mut opts = HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "token".into(),
                dir.path().display().to_string(),
            );
            opts.cua_desk = Some(desk);
            let codex = FakeEngine::new(FakeScript {
                auto_finish: false,
                ..FakeScript::default()
            });
            codex.set_probe(Ok(serde_json::from_value(serde_json::json!({
                "installed": true,
                "version": "1.0.0",
                "status": "ready",
                "auth": {"status": "authenticated", "type": "chatgpt"},
                "models": [],
                "checkedAt": "2026-12-10T00:00:00Z"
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
                "reqId": "r-prov-wake",
                "clientRequestId": "refresh-prov-wake"
            })))
            .await
            .unwrap();
            WakeHarness {
                host,
                codex,
                _dir: dir,
            }
        }

        fn cmd(v: serde_json::Value) -> crate::api::Command {
            serde_json::from_value(v).unwrap()
        }

        async fn thread(&self, tag: &str, mode: &str) -> ThreadId {
            self.host
                .command(Self::cmd(serde_json::json!({
                    "type": "start_thread",
                    "reqId": format!("s-{tag}"),
                    "clientRequestId": format!("start-{tag}"),
                    "kind": "user",
                    "title": tag,
                    "runtimeMode": mode,
                    "modelSelection": {"instanceId": "codex", "model": "m"}
                })))
                .await
                .unwrap()
                .thread_id
                .unwrap()
        }

        async fn person_says(&self, thread: &ThreadId, key: &str, text: &str) {
            self.host
                .command(Self::cmd(serde_json::json!({
                    "type": "send_input",
                    "reqId": format!("in-{key}"),
                    "clientRequestId": key,
                    "threadId": thread,
                    "text": text,
                    "mode": "followup"
                })))
                .await
                .unwrap();
        }

        /// A host wake as the live host sends it: a remote peer's report (deliver_report.rs) or a
        /// PR watch update (pr_watch/batch.rs).
        async fn wake(&self, thread: &ThreadId, remote: bool, key: &str, mode: Option<InputMode>) {
            use crate::core::actor::{Msg, NewInput};
            let from = if remote {
                InputSource::Child {
                    thread_id: ThreadId::new("thr_remote_peer_lane"),
                }
            } else {
                InputSource::System
            };
            crate::core::commands::ask(&self.host, thread, |tx| {
                Msg::Wake(
                    NewInput {
                        caller_run: None,
                        from,
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        text: "<remote_reports>cc-02 Completed</remote_reports>".into(),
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

        async fn caller(&self, thread: &ThreadId, not: Option<&RunId>) -> crate::api::Caller {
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
                            return crate::api::Caller {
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
                    .map(|l| format!("{:?}", l.event).chars().take(220).collect())
                    .collect();
                panic!(
                    "no new active run (not {not:?}); runtime {:?}; log tail (newest first): {tail:#?}",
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

        async fn foreground(&self, caller: &crate::api::Caller) -> crate::api::SurfaceResult {
            crate::mcp::extra_dispatch::handle_host(
            &self.host,
            caller,
            "computer_use.request",
            serde_json::json!({"purpose": "drive the desktop", "foreground": true, "minutes": 15}),
        )
        .await
        .unwrap()
        }

        fn open_ids(&self, thread: &ThreadId) -> Vec<RequestId> {
            self.host
                .store()
                .fold(thread)
                .map(|f| f.open_requests.into_iter().map(|r| r.request_id).collect())
                .unwrap_or_default()
        }

        /// The person's answer from the needs-you card.
        async fn resolve(
            &self,
            thread: &ThreadId,
            card: &RequestId,
            outcome: &str,
        ) -> crate::api::CommandReply {
            self.host
                .command(Self::cmd(serde_json::json!({
                    "type": "resolve_request",
                    "reqId": format!("res-{card}-{outcome}"),
                    "clientRequestId": format!("res-{card}-{outcome}"),
                    "threadId": thread,
                    "requestId": card,
                    "outcome": outcome
                })))
                .await
        }

        fn resolution(
            &self,
            thread: &ThreadId,
            id: &RequestId,
        ) -> Option<goat2_contracts::RequestResolved> {
            self.host
                .store()
                .read_after(thread, 0)
                .unwrap()
                .into_iter()
                .find_map(|l| match l.event {
                    LogEvent::RequestResolved(r) if &r.request_id == id => Some(r),
                    _ => None,
                })
        }
    }

    fn granted(result: &crate::api::SurfaceResult) -> bool {
        matches!(result, crate::api::SurfaceResult::Ok { value, .. } if value["granted"] == serde_json::json!(true))
    }

    /// Bug 1: a person's run on a FullAccess thread keeps foreground computer use when a remote
    /// report and a PR watch update are steered into it seconds later.
    #[tokio::test]
    async fn full_access_person_run_keeps_foreground_when_report_and_pr_watch_wakes_steer_in() {
        let h = WakeHarness::open().await;
        let thread = h.thread("fa-coordinator", "full-access").await;
        h.person_says(&thread, "person-1", "take a look at the app on screen")
            .await;
        let caller = h.caller(&thread, None).await;
        let desk = h.host.cua_desk().expect("desk").clone();
        assert!(desk.full_access_run(&thread, &caller.run_id).await);

        h.wake(
            &thread,
            true,
            "remote-report:corr_live:seq:1",
            Some(InputMode::Steer),
        )
        .await;
        // A host System wake (pr_watch needs a registered watch; a background wait's result
        // takes the same host-wake path, see desk_log::is_host_wake_input).
        h.wake(
            &thread,
            false,
            "background-wait:wake_live",
            Some(InputMode::Steer),
        )
        .await;
        let run = caller.run_id.clone();
        h.until("both wakes steered into the person's run", |host| {
        let lines = host.store().read_after(&thread, 0).unwrap();
        let wakes: Vec<_> = lines
            .iter()
            .filter_map(|l| match &l.event {
                LogEvent::InputAccepted(i)
                    if i.client_request_id.starts_with("remote-report:")
                        || i.client_request_id.starts_with("background-wait:") =>
                {
                    Some(i.input_id.clone())
                }
                _ => None,
            })
            .collect();
        wakes.len() == 2
            && wakes.iter().all(|id| {
                lines.iter().any(|l| {
                    matches!(&l.event, LogEvent::InputSteering(s) if &s.input_id == id && s.run_id == run)
                        || matches!(&l.event, LogEvent::InputDelivered(d) if &d.input_id == id && d.run_id == run)
                })
            })
    })
    .await;
        assert_eq!(
            h.host.runtime_of(&thread).and_then(|rt| rt.active_run),
            Some(run.clone())
        );

        assert!(
            desk.full_access_run(&thread, &run).await,
            "a remote report / PR watch wake steered into a person's FullAccess run must not strip it"
        );
        assert_eq!(desk.active_run_full_access(&thread).await, Some(true));
        let result = h.foreground(&caller).await;
        assert!(
            granted(&result),
            "foreground must be granted, got {result:?}"
        );
        assert!(
            h.open_ids(&thread).is_empty(),
            "no approval card on a FullAccess person run"
        );
    }

    /// Bug 1 boundary: a run that only a remote report started (no person input in it) controls the
    /// foreground in full access, but never counts as a person's run, also after a late approval.
    #[tokio::test]
    async fn full_access_wake_only_run_gets_foreground_and_a_late_approval_adds_no_person() {
        let h = WakeHarness::open().await;
        let thread = h.thread("fa-wake-only", "full-access").await;
        h.person_says(&thread, "person-1", "start").await;
        let first = h.caller(&thread, None).await;
        assert!(h.codex.finish_turn(&thread, "done"));
        h.until("idle", |host| {
            host.runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none())
        })
        .await;
        h.wake(&thread, true, "remote-report:corr_only:seq:1", None)
            .await;
        let caller = h.caller(&thread, Some(&first.run_id)).await;
        let desk = h.host.cua_desk().expect("desk").clone();
        assert!(!desk.full_access_run(&thread, &caller.run_id).await);
        let result = h.foreground(&caller).await;
        assert!(
            granted(&result),
            "foreground needs no card in full access (owner 2026-12-26), got {result:?}"
        );
        assert!(h.open_ids(&thread).is_empty(), "no card was opened");
        // Typing a saved secret in the foreground still opens it.
        desk.ask_foreground(&thread, &caller.run_id, "type a saved secret")
            .await
            .unwrap();
        let card = crate::cua::desk::foreground_request_id(&thread, &caller.run_id);
        assert_eq!(h.open_ids(&thread), vec![card.clone()]);

        // The person approves after that run ended: the answered run gets exactly foreground
        // control for itself, never the FullAccess admission of a person-started run (review P1).
        assert!(h.codex.finish_turn(&thread, "asked; waiting"));
        h.until("idle", |host| {
            host.runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none())
        })
        .await;
        h.resolve(&thread, &card, "accept").await.unwrap();
        let answered = h.caller(&thread, Some(&caller.run_id)).await;
        assert!(desk.foreground_allowed(&thread, &answered.run_id).await);
        assert!(!desk.full_access_run(&thread, &answered.run_id).await);
        assert!(!desk.person_started(&thread, &answered.run_id).await);
        assert!(granted(&h.foreground(&answered).await));
        let apps = crate::mcp::extra_dispatch::handle_host(
            &h.host,
            &answered,
            "computer_use.request",
            serde_json::json!({"purpose": "use an app", "apps": ["com.apple.calculator"]}),
        )
        .await
        .unwrap();
        assert!(
            granted(&apps),
            "apps need no card in full access (owner 2026-12-26), got {apps:?}"
        );
    }

    /// A late app Decline carries into the answered run (it also blocks @App mention admission
    /// there); a late app Approve never does (round 2 review).
    #[tokio::test]
    async fn late_app_decline_carries_and_late_app_approve_does_not() {
        let h = WakeHarness::open().await;
        let desk = h.host.cua_desk().expect("desk").clone();
        for (tag, outcome, carried) in [
            (
                "aa-app-decline",
                "decline",
                Some(crate::cua::approvals::AppAnswer::Deny),
            ),
            ("aa-app-accept", "accept", None),
        ] {
            let thread = h.thread(tag, "approval-required").await;
            h.person_says(&thread, &format!("{tag}-person"), "use the calculator")
                .await;
            let caller = h.caller(&thread, None).await;
            let asked = crate::mcp::extra_dispatch::handle_host(
                &h.host,
                &caller,
                "computer_use.request",
                serde_json::json!({"purpose": "use an app", "apps": ["com.apple.calculator"]}),
            )
            .await
            .unwrap();
            assert!(
                matches!(asked, crate::api::SurfaceResult::NeedsHuman { .. }),
                "{tag}: {asked:?}"
            );
            let card = h
                .host
                .store()
                .fold(&thread)
                .and_then(|f| {
                    f.open_requests
                        .into_iter()
                        .find(|r| crate::cua::desk::is_person_cua_card(&thread, r))
                })
                .expect("app card")
                .request_id;
            assert!(h.codex.finish_turn(&thread, "asked; waiting"));
            h.until("idle", |host| {
                host.runtime_of(&thread)
                    .is_some_and(|rt| rt.active_run.is_none())
            })
            .await;
            assert!(h.open_ids(&thread).contains(&card), "{tag}: kept");
            h.resolve(&thread, &card, outcome).await.unwrap();
            let answered = h.caller(&thread, Some(&caller.run_id)).await;
            assert_eq!(
                desk.answer(&thread, &answered.run_id, "com.apple.calculator")
                    .await,
                carried,
                "{tag}"
            );
            assert!(!desk.foreground_allowed(&thread, &answered.run_id).await);
        }
    }

    /// The person's Stop drops a late approval still waiting behind another run: the run its
    /// answer starts after the Stop gets no foreground control (round 2 review).
    #[tokio::test]
    async fn person_stop_drops_a_pending_late_approval() {
        let h = WakeHarness::open().await;
        let thread = h.thread("aa-stop-carry", "approval-required").await;
        h.person_says(&thread, "person-1", "use the desktop").await;
        let caller = h.caller(&thread, None).await;
        let card = match h.foreground(&caller).await {
            crate::api::SurfaceResult::NeedsHuman { handoff, .. } => {
                RequestId::new(handoff.handoff_id)
            }
            other => panic!("expected the foreground card, got {other:?}"),
        };
        assert!(h.codex.finish_turn(&thread, "asked; waiting"));
        h.until("idle", |host| {
            host.runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none())
        })
        .await;
        // Another run is going when the person approves: the answer waits behind it.
        h.person_says(&thread, "person-2", "something else first")
            .await;
        let busy = h.caller(&thread, Some(&caller.run_id)).await;
        h.resolve(&thread, &card, "accept").await.unwrap();
        assert_eq!(
            h.host.runtime_of(&thread).and_then(|rt| rt.active_run),
            Some(busy.run_id.clone()),
            "the answer did not start a run while another one runs"
        );
        h.host
            .command(WakeHarness::cmd(serde_json::json!({
                "type": "stop_thread",
                "reqId": "stop-carry",
                "clientRequestId": "stop-carry",
                "threadId": thread
            })))
            .await
            .unwrap();
        h.until("stopped", |host| {
            host.runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none())
        })
        .await;
        h.host
            .command(WakeHarness::cmd(serde_json::json!({
                "type": "resume_queue",
                "reqId": "resume-carry",
                "clientRequestId": "resume-carry",
                "threadId": thread
            })))
            .await
            .unwrap();
        let answered = h.caller(&thread, Some(&busy.run_id)).await;
        let desk = h.host.cua_desk().expect("desk").clone();
        assert!(
            !desk.foreground_allowed(&thread, &answered.run_id).await,
            "a late approval never outlives the person's Stop"
        );
    }

    /// A late Decline carries as Decline for the run it starts.
    #[tokio::test]
    async fn late_decline_of_a_foreground_card_denies_the_answered_run() {
        let h = WakeHarness::open().await;
        let thread = h.thread("aa-decline", "approval-required").await;
        h.person_says(&thread, "person-1", "use the desktop").await;
        let caller = h.caller(&thread, None).await;
        let card = match h.foreground(&caller).await {
            crate::api::SurfaceResult::NeedsHuman { handoff, .. } => {
                RequestId::new(handoff.handoff_id)
            }
            other => panic!("expected the foreground card, got {other:?}"),
        };
        assert!(h.codex.finish_turn(&thread, "asked; waiting"));
        h.until("idle", |host| {
            host.runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none())
        })
        .await;
        h.resolve(&thread, &card, "decline").await.unwrap();
        let answered = h.caller(&thread, Some(&caller.run_id)).await;
        let desk = h.host.cua_desk().expect("desk").clone();
        assert!(desk.foreground_denied(&thread, &answered.run_id).await);
        assert!(!desk.foreground_allowed(&thread, &answered.run_id).await);
        let result = h.foreground(&answered).await;
        assert!(
            matches!(&result, crate::api::SurfaceResult::Error { .. }),
            "foreground is declined in the answered run, got {result:?}"
        );
    }

    /// The person's Stop on an idle thread closes a card its ended run left open.
    #[tokio::test]
    async fn person_stop_while_idle_closes_a_card_left_by_an_ended_run() {
        let h = WakeHarness::open().await;
        let thread = h.thread("aa-idle-stop", "approval-required").await;
        h.person_says(&thread, "person-1", "use the desktop").await;
        let caller = h.caller(&thread, None).await;
        let card = match h.foreground(&caller).await {
            crate::api::SurfaceResult::NeedsHuman { handoff, .. } => {
                RequestId::new(handoff.handoff_id)
            }
            other => panic!("expected the foreground card, got {other:?}"),
        };
        assert!(h.codex.finish_turn(&thread, "asked; waiting"));
        h.until("idle", |host| {
            host.runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none())
        })
        .await;
        assert!(h.open_ids(&thread).contains(&card));
        h.host
            .command(WakeHarness::cmd(serde_json::json!({
                "type": "stop_thread",
                "reqId": "stop-idle",
                "clientRequestId": "stop-idle",
                "threadId": thread
            })))
            .await
            .unwrap();
        assert!(!h.open_ids(&thread).contains(&card));
        assert_eq!(
            h.resolution(&thread, &card).map(|r| r.outcome),
            Some(RequestOutcome::Cancel)
        );
        assert!(
            h.resolve(&thread, &card, "accept").await.is_err(),
            "a stopped card takes no answer"
        );
    }

    /// A card past its expiresAt takes no answer even before the expiry sweep reaches it.
    #[tokio::test]
    async fn answer_after_expiry_is_refused_and_the_card_expires() {
        let h = WakeHarness::open().await;
        let thread = h.thread("aa-late-expired", "approval-required").await;
        h.person_says(&thread, "person-1", "use the desktop").await;
        let caller = h.caller(&thread, None).await;
        let card = match crate::mcp::extra_dispatch::handle_host(
            &h.host,
            &caller,
            "computer_use.request",
            serde_json::json!({"purpose": "drive the desktop", "foreground": true, "timeoutMs": 1}),
        )
        .await
        .unwrap()
        {
            crate::api::SurfaceResult::NeedsHuman { handoff, .. } => {
                RequestId::new(handoff.handoff_id)
            }
            other => panic!("expected the foreground card, got {other:?}"),
        };
        assert!(h.codex.finish_turn(&thread, "asked; waiting"));
        h.until("idle", |host| {
            host.runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none())
        })
        .await;
        // discipline-allow: test-fixed-sleep lets the 1 ms expiresAt pass on the wall clock
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        assert!(h.resolve(&thread, &card, "accept").await.is_err());
        assert_eq!(
            h.resolution(&thread, &card).map(|r| r.outcome),
            Some(RequestOutcome::Expired)
        );
        assert!(
            h.host
                .runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none()),
            "an expired card wakes nothing"
        );
    }

    /// Bug 2: the open foreground card survives a report waking the thread and the asking turn
    /// ending; the person's later Approve reaches the agent and the next run can use it.
    #[tokio::test]
    async fn open_foreground_card_survives_report_wakes_and_turn_end_until_the_person_answers() {
        let h = WakeHarness::open().await;
        let thread = h.thread("aa-coordinator", "approval-required").await;
        h.person_says(&thread, "person-1", "use the desktop").await;
        let caller = h.caller(&thread, None).await;
        let card = match h.foreground(&caller).await {
            crate::api::SurfaceResult::NeedsHuman { handoff, .. } => {
                RequestId::new(handoff.handoff_id)
            }
            other => panic!("expected the foreground card, got {other:?}"),
        };
        assert!(h.open_ids(&thread).contains(&card));

        // The live sequence: the agent ends its turn so the person can click Approve, and a
        // lane's report arrives seconds later and starts the next run; then another one.
        assert!(
            h.codex
                .finish_turn(&thread, "asked for foreground; waiting")
        );
        h.until("idle", |host| {
            host.runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none())
        })
        .await;
        assert!(
            h.open_ids(&thread).contains(&card),
            "dismissed when the asking turn ended: {:?}",
            h.resolution(&thread, &card)
        );
        h.wake(&thread, true, "remote-report:corr_cc02:seq:1", None)
            .await;
        let report_run = h.caller(&thread, Some(&caller.run_id)).await;
        assert!(
            h.open_ids(&thread).contains(&card),
            "dismissed when the report started the next run"
        );
        assert!(h.codex.finish_turn(&thread, "report read"));
        h.until("idle", |host| {
            host.runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none())
        })
        .await;
        assert!(h.open_ids(&thread).contains(&card));
        h.wake(&thread, true, "remote-report:corr_cc02:seq:2", None)
            .await;
        let after = h.caller(&thread, Some(&report_run.run_id)).await;
        assert!(h.open_ids(&thread).contains(&card));
        assert!(h.codex.finish_turn(&thread, "second report read"));
        h.until("idle", |host| {
            host.runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none())
        })
        .await;

        // The person approves: the decision is recorded and reaches the thread as its next run.
        h.host
            .command(WakeHarness::cmd(serde_json::json!({
                "type": "resolve_request",
                "reqId": "res-fg",
                "clientRequestId": "res-fg-key",
                "threadId": thread,
                "requestId": card,
                "outcome": "accept"
            })))
            .await
            .unwrap();
        assert_eq!(
            h.resolution(&thread, &card).map(|r| r.outcome),
            Some(RequestOutcome::Accept)
        );
        let answered = h.caller(&thread, Some(&after.run_id)).await;
        let desk = h.host.cua_desk().expect("desk").clone();
        assert!(
            desk.foreground_allowed(&thread, &answered.run_id).await,
            "the run the person's late Approve started carries the approval"
        );
        assert!(
            !desk.person_started(&thread, &answered.run_id).await,
            "the late answer is a host follow-up, never the person's own message"
        );
        let result = h.foreground(&answered).await;
        assert!(
            granted(&result),
            "foreground in the answered run, got {result:?}"
        );
        assert!(h.open_ids(&thread).is_empty());
    }

    /// Bug 2 boundary: the person's Stop still closes the card.
    #[tokio::test]
    async fn open_foreground_card_closes_on_person_stop() {
        let h = WakeHarness::open().await;
        let thread = h.thread("aa-stop", "approval-required").await;
        h.person_says(&thread, "person-1", "use the desktop").await;
        let caller = h.caller(&thread, None).await;
        let card = match h.foreground(&caller).await {
            crate::api::SurfaceResult::NeedsHuman { handoff, .. } => {
                RequestId::new(handoff.handoff_id)
            }
            other => panic!("expected the foreground card, got {other:?}"),
        };
        h.host
            .command(WakeHarness::cmd(serde_json::json!({
                "type": "stop_thread",
                "reqId": "stop-1",
                "clientRequestId": "stop-1",
                "threadId": thread
            })))
            .await
            .unwrap();
        h.until("card closed by Stop", |host| {
            !host
                .store()
                .fold(&thread)
                .is_some_and(|f| f.open_requests.iter().any(|r| r.request_id == card))
        })
        .await;
        assert_eq!(
            h.resolution(&thread, &card).map(|r| r.outcome),
            Some(RequestOutcome::Cancel)
        );
    }

    /// Bug 2 boundary: a card that outlived its run closes on its expiry (never while its run is
    /// still going), and expiry decides nothing.
    #[tokio::test]
    async fn person_card_left_by_an_ended_run_expires() {
        let h = WakeHarness::open().await;
        let thread = h.thread("aa-expiry", "approval-required").await;
        h.person_says(&thread, "person-1", "use the desktop").await;
        let caller = h.caller(&thread, None).await;
        let result = crate::mcp::extra_dispatch::handle_host(
            &h.host,
            &caller,
            "computer_use.request",
            serde_json::json!({"purpose": "drive the desktop", "foreground": true, "timeoutMs": 1}),
        )
        .await
        .unwrap();
        let card = match result {
            crate::api::SurfaceResult::NeedsHuman { handoff, .. } => {
                RequestId::new(handoff.handoff_id)
            }
            other => panic!("expected the foreground card, got {other:?}"),
        };
        let opened = h
            .host
            .store()
            .fold(&thread)
            .and_then(|f| f.open_requests.into_iter().find(|r| r.request_id == card))
            .expect("open card");
        let later = goat2_engine_api::time::now_ms() + 1_000;
        assert!(
            !crate::cua::desk::person_card_due(&thread, &opened, Some(&caller.run_id), later),
            "never due while its own run is active"
        );
        crate::bot::expiry::sweep(&h.host).await;
        assert!(h.open_ids(&thread).contains(&card));

        assert!(h.codex.finish_turn(&thread, "asked; waiting"));
        h.until("idle", |host| {
            host.runtime_of(&thread)
                .is_some_and(|rt| rt.active_run.is_none())
        })
        .await;
        assert!(
            h.open_ids(&thread).contains(&card),
            "kept past the run's end"
        );
        assert!(crate::cua::desk::person_card_due(
            &thread, &opened, None, later
        ));
        // A card without expiresAt waits the default from when it opened.
        let mut no_expiry = opened.clone();
        no_expiry.expires_at = None;
        assert!(!crate::cua::desk::person_card_due(
            &thread,
            &no_expiry,
            None,
            goat2_engine_api::time::now_ms()
        ));
        assert!(crate::cua::desk::person_card_due(
            &thread,
            &no_expiry,
            None,
            goat2_engine_api::time::now_ms() + 16 * 60_000
        ));
        // discipline-allow: test-fixed-sleep lets the 1 ms expiresAt pass on the wall clock
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        crate::bot::expiry::sweep(&h.host).await;
        assert_eq!(
            h.resolution(&thread, &card).map(|r| r.outcome),
            Some(RequestOutcome::Expired)
        );
        assert!(!h.open_ids(&thread).contains(&card));
        let desk = h.host.cua_desk().expect("desk").clone();
        assert!(!desk.foreground_allowed(&thread, &caller.run_id).await);
    }
}
