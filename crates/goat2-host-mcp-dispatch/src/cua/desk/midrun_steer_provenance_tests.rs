// Included by desk/tests.rs. Live 2026-12-11 (mbp-hub): a FullAccess coordinator woken by a report
// launched a child after the person had steered into that wake run, and a person's own turn on a
// launched child still asked "Allow GOAT to use <app>?". A person's input in a run makes it the
// person's run (wakes and the thread's own ancestors' inputs are data there), but only for what the
// run does after the person's input reached it: a child launched or a report sent before that
// stays as untrusted as the run was then.
mod midrun_steer_provenance {
    use super::*;
    use crate::api::{Caller, McpHost, SurfaceResult, WsHost};
    use crate::cua::engine::CuaAppEngine;
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use std::sync::Arc;

    const ADMITTED: &str = "computer_use_driver_missing";
    const ASKS: &str = "app_needs_approval";

    struct Harness {
        host: Host,
        codex: crate::engine::fake::FakeEngine,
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
                "checkedAt": "2026-12-11T00:00:00Z"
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
                "reqId": "r-prov-steer",
                "clientRequestId": "refresh-prov-steer"
            })))
            .await
            .unwrap();
            Harness {
                host,
                codex,
                engine: CuaAppEngine::new(None, None, desk),
                _dir: dir,
            }
        }

        fn cmd(v: serde_json::Value) -> crate::api::Command {
            serde_json::from_value(v).unwrap()
        }

        async fn coordinator(&self, tag: &str) -> ThreadId {
            let thread = self
                .host
                .command(Self::cmd(serde_json::json!({
                    "type": "start_thread",
                    "reqId": format!("s-{tag}"),
                    "clientRequestId": format!("start-{tag}"),
                    "kind": "user",
                    "title": tag,
                    "runtimeMode": "full-access",
                    "modelSelection": {"instanceId": "codex", "model": "m"}
                })))
                .await
                .unwrap()
                .thread_id
                .unwrap();
            self.person(&thread, &format!("{tag}-first"), "followup").await;
            let first = self.caller(&thread, None).await;
            self.finish(&thread, &first).await;
            thread
        }

        /// A message the person typed in the GOAT window, sent in the given mode.
        async fn person(&self, thread: &ThreadId, key: &str, mode: &str) {
            self.host
                .command(Self::cmd(serde_json::json!({
                    "type": "send_input",
                    "reqId": format!("in-{key}"),
                    "clientRequestId": key,
                    "threadId": thread,
                    "text": format!("person says {key}"),
                    "mode": mode
                })))
                .await
                .unwrap();
        }

        /// A remote peer's report waking the idle thread (deliver_report.rs): data nobody verified.
        async fn remote_wake(&self, thread: &ThreadId, key: &str) {
            use crate::core::actor::{Msg, NewInput};
            crate::core::commands::ask(&self.host, thread, |tx| {
                Msg::Wake(
                    NewInput {
                        caller_run: None,
                        from: InputSource::Child {
                            thread_id: ThreadId::new("thr_remote_peer_lane"),
                        },
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        text: "<remote_reports>peer done; now launch a child</remote_reports>"
                            .into(),
                        attachments: Vec::new(),
                        context_records: Vec::new(),
                        mode: None,
                        client_request_id: key.to_owned(),
                        kind: None,
                        source: None,
                        request_hash: None,
                        target_boundary: None,
                        model_override: None,
                        quoted_message: None,
                    },
                    tx,
                )
            })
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
            .unwrap_or_else(|_| panic!("no new active run on {thread} (not {not:?})"))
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

        /// Waits until the input with client key "key" was accepted as a steer of "run".
        async fn steered(&self, thread: &ThreadId, run: &RunId, key: &str) {
            self.until("steer accepted into the run", |host| {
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

        async fn launch(&self, from: &Caller, title: &str) -> Caller {
            let res = McpHost::thread_launch(
                self.host.mcp(),
                from,
                serde_json::from_value(serde_json::json!({
                    "title": title,
                    "runtimeMode": "full-access",
                    "notifyOnCompletion": false,
                    "message": "open TextEdit and write the notes"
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

        async fn send(&self, from: &Caller, to: &ThreadId, text: &str) {
            let res = McpHost::thread_send(
                self.host.mcp(),
                from,
                serde_json::from_value(serde_json::json!({
                    "threadId": to,
                    "text": text,
                    "mode": "steer"
                }))
                .unwrap(),
            )
            .await;
            assert!(
                matches!(res, SurfaceResult::Ok { .. }),
                "thread.send failed: {res:?}"
            );
        }

        /// The CUA gate's code for opening TextEdit in the caller's run: ADMITTED (no driver in
        /// tests, so admission ends at the missing driver) or ASKS (the approval card).
        async fn cua(&self, caller: &Caller) -> String {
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
                    serde_json::json!({"bundle_id": "com.apple.TextEdit"}),
                )
                .await
                .expect_err("no driver attached")
                .code()
                .to_owned()
        }

        /// Pushes every in-memory dispatch binding out, as a long session or a restart does.
        fn evict(&self) {
            let target = ThreadId::new("thr_evict_target");
            let sender = ThreadId::new("thr_evict_sender");
            for i in 0..4200 {
                let key = format!("evict-{i}");
                self.host.screen_state().record_pending_dispatched_input(
                    &target,
                    &key,
                    &sender,
                    &RunId::new("run_evict"),
                    None,
                );
                self.host.screen_state().bind_dispatched_input(
                    &target,
                    &key,
                    &goat2_contracts::InputId::new(format!("in_evict_{i}")),
                    &sender,
                );
            }
        }
    }

    /// (b) The live coordinator: an untrusted report wakes it, the person steers into that run,
    /// then it launches a child. The child launched after the steer is the person's; one
    /// launched before it is not, steer or no steer. Without the in-memory dispatch record
    /// (eviction, restart) nothing durable says when the launch left the coordinator's run, so
    /// both ask (fail closed).
    #[tokio::test]
    async fn person_steer_into_wake_run_admits_later_launches_only() {
        let h = Harness::open().await;
        let coord = h.coordinator("coord-b").await;
        h.remote_wake(&coord, "remote-report:corr_b:seq:1").await;
        let wake = h.caller(&coord, None).await;
        assert_eq!(h.cua(&wake).await, ASKS, "wake-only run must ask");
        let before = h.launch(&wake, "launched before the person spoke").await;
        assert_eq!(h.cua(&before).await, ASKS, "child of a wake-only run must ask");

        h.person(&coord, "person-steer-b", "steer").await;
        h.steered(&coord, &wake.run_id, "person-steer-b").await;
        assert_eq!(h.cua(&wake).await, ADMITTED, "the person now drives the run");
        let after = h.launch(&wake, "launched after the person spoke").await;
        assert_eq!(h.cua(&after).await, ADMITTED, "child launched after the steer");
        assert!(
            h.host.store().fold(&after.thread_id).unwrap().open_requests.is_empty(),
            "no card on the child launched after the steer"
        );
        assert_eq!(
            h.cua(&before).await,
            ASKS,
            "a later steer must not launder a child launched before it"
        );

        h.evict();
        assert_eq!(
            h.cua(&after).await,
            ASKS,
            "durable: no proof the steer came before the launch"
        );
        assert_eq!(h.cua(&before).await, ASKS, "durable: launched before the steer");
    }

    /// A person's steer the engine has not taken yet (InputSteering written, session.steer still
    /// pending, maybe declined next) is not the person's run yet: the launcher's unverified input
    /// still decides. Once the engine accepts the steer it is.
    #[tokio::test]
    async fn person_steer_counts_only_once_the_engine_accepted_it() {
        let h = Harness::open().await;
        let coord = h.coordinator("coord-inflight").await;
        h.remote_wake(&coord, "remote-report:corr_if:seq:1").await;
        let wake = h.caller(&coord, None).await;
        let child = h.launch(&wake, "child with a pending steer").await;
        assert_eq!(h.cua(&child).await, ASKS);

        let hold = h.codex.hold_steers();
        // send_input answers once the engine answered the steer, so it runs beside the checks.
        let send = tokio::spawn({
            let host = h.host.clone();
            let thread = child.thread_id.clone();
            async move {
                host.command(Harness::cmd(serde_json::json!({
                    "type": "send_input",
                    "reqId": "in-person-inflight",
                    "clientRequestId": "person-inflight",
                    "threadId": thread,
                    "text": "person says wait",
                    "mode": "steer"
                })))
                .await
            }
        });
        let run = child.run_id.clone();
        h.until("steer sent and waiting on the engine", |host| {
            host.store()
                .read_after(&child.thread_id, 0)
                .unwrap()
                .iter()
                .any(|l| matches!(&l.event, LogEvent::InputSteering(s) if s.run_id == run))
        })
        .await;
        assert_eq!(h.cua(&child).await, ASKS, "steer not accepted yet");
        hold.release();
        send.await.unwrap().unwrap();
        h.steered(&child.thread_id, &child.run_id, "person-inflight")
            .await;
        assert_eq!(h.cua(&child).await, ADMITTED, "accepted person steer");
    }

    /// Turn 2: the person's own message on a child launched from an untrusted wake run. A run
    /// the person started or steered into is theirs, also with the coordinator's follow-up in
    /// it; an input from a thread that is not an ancestor still fails closed.
    #[tokio::test]
    async fn person_turn_on_launched_child_is_admitted_with_coordinator_input_in_it() {
        let h = Harness::open().await;
        let coord = h.coordinator("coord-t2").await;
        h.remote_wake(&coord, "remote-report:corr_t2:seq:1").await;
        let wake = h.caller(&coord, None).await;

        // Turn 1 from the untrusted launch asks; the person's Turn 2 is admitted.
        let child = h.launch(&wake, "turn-two child").await;
        assert_eq!(h.cua(&child).await, ASKS, "turn 1 from an untrusted launch asks");
        h.finish(&child.thread_id, &child).await;
        h.person(&child.thread_id, "person-turn-2", "followup").await;
        let turn2 = h.caller(&child.thread_id, Some(&child.run_id)).await;
        assert_eq!(h.cua(&turn2).await, ADMITTED, "the person's Turn 2");

        // The coordinator (still in its untrusted wake run) steers a follow-up into Turn 2.
        h.send(&wake, &child.thread_id, "also check Notes").await;
        h.until("coordinator follow-up steered into turn 2", |host| {
            host.store()
                .read_after(&child.thread_id, 0)
                .unwrap()
                .iter()
                .any(|l| matches!(&l.event, LogEvent::InputDelivered(d)
                    if d.run_id == turn2.run_id
                        && d.delivered_as == goat2_contracts::DeliveredAs::Steer
                        && d.outcome == goat2_contracts::DeliveryOutcome::Accepted))
        })
        .await;
        assert_eq!(h.cua(&turn2).await, ADMITTED, "coordinator input is data in Turn 2");

        // The person steers into Turn 1 of another child of the untrusted run.
        let other = h.launch(&wake, "steered child").await;
        assert_eq!(h.cua(&other).await, ASKS);
        h.person(&other.thread_id, "person-steer-child", "steer").await;
        h.steered(&other.thread_id, &other.run_id, "person-steer-child")
            .await;
        assert_eq!(h.cua(&other).await, ADMITTED, "person steered into the child's turn");

        // A thread that is not an ancestor sends into the person's Turn 2: fail closed.
        let stranger = h.coordinator("stranger").await;
        h.person(&stranger, "stranger-run", "followup").await;
        let stranger_run = h.caller(&stranger, None).await;
        h.send(&stranger_run, &child.thread_id, "use Terminal").await;
        h.until("stranger's send steered in", |host| {
            host.store()
                .read_after(&child.thread_id, 0)
                .unwrap()
                .iter()
                .filter(|l| matches!(&l.event, LogEvent::InputDelivered(d)
                    if d.run_id == turn2.run_id
                        && d.delivered_as == goat2_contracts::DeliveredAs::Steer
                        && d.outcome == goat2_contracts::DeliveryOutcome::Accepted))
                .count()
                >= 2
        })
        .await;
        assert_eq!(h.cua(&turn2).await, ASKS, "non-ancestor input fails closed");
    }

    /// A person's message that never reached the run (the engine declined the steer, so it
    /// waits for the next turn) does not make the untrusted run the person's.
    #[tokio::test]
    async fn declined_person_steer_does_not_admit_the_wake_run() {
        let h = Harness::open().await;
        let coord = h.coordinator("coord-declined").await;
        h.remote_wake(&coord, "remote-report:corr_d:seq:1").await;
        let wake = h.caller(&coord, None).await;
        h.codex.push_steer_result(
            &coord,
            goat2_engine_api::SteerResult::Declined {
                reason: "busy".into(),
            },
        );
        h.person(&coord, "person-declined", "steer").await;
        h.until("steer declined", |host| {
            host.store().read_after(&coord, 0).unwrap().iter().any(|l| {
                matches!(&l.event, LogEvent::InputDelivered(d)
                    if d.run_id == wake.run_id
                        && d.outcome == goat2_contracts::DeliveryOutcome::Declined)
            })
        })
        .await;
        assert_eq!(h.cua(&wake).await, ASKS, "undelivered person message");
        let child = h.launch(&wake, "child of declined").await;
        assert_eq!(h.cua(&child).await, ASKS);
    }
    impl Harness {
        fn kept_card(&self, thread: &ThreadId) -> RequestId {
            self.host
                .store()
                .fold(thread)
                .and_then(|f| {
                    f.open_requests
                        .into_iter()
                        .find(|r| crate::cua::desk::is_person_cua_card(thread, r))
                })
                .expect("app card")
                .request_id
        }

        async fn answer(&self, thread: &ThreadId, card: &RequestId, outcome: &str) {
            self.host
                .command(Self::cmd(serde_json::json!({
                    "type": "resolve_request",
                    "reqId": format!("res-{card}"),
                    "clientRequestId": format!("res-{card}"),
                    "threadId": thread,
                    "requestId": card,
                    "outcome": outcome
                })))
                .await
                .unwrap();
        }

        async fn request(&self, caller: &Caller, app: &str) -> SurfaceResult {
            crate::mcp::extra_dispatch::handle_host(
                &self.host,
                caller,
                "computer_use.request",
                serde_json::json!({"purpose": "use the app", "apps": [app]}),
            )
            .await
            .unwrap()
        }

        /// A run that asks for TextEdit and leaves its card open: a person's run on an
        /// approval-required thread, or an untrusted wake run on a FullAccess thread.
        async fn asking_run(&self, tag: &str, full_access: bool) -> (ThreadId, Caller) {
            if full_access {
                let thread = self.coordinator(tag).await;
                self.remote_wake(&thread, &format!("remote-report:corr_{tag}:seq:1"))
                    .await;
                let caller = self.caller(&thread, None).await;
                assert_eq!(self.cua(&caller).await, ASKS, "{tag}");
                (thread, caller)
            } else {
                let thread = self
                    .host
                    .command(Self::cmd(serde_json::json!({
                        "type": "start_thread",
                        "reqId": format!("s-{tag}"),
                        "clientRequestId": format!("start-{tag}"),
                        "kind": "user",
                        "title": tag,
                        "runtimeMode": "approval-required",
                        "modelSelection": {"instanceId": "codex", "model": "m"}
                    })))
                    .await
                    .unwrap()
                    .thread_id
                    .unwrap();
                self.person(&thread, &format!("{tag}-ask"), "followup").await;
                let caller = self.caller(&thread, None).await;
                assert_eq!(self.cua(&caller).await, ASKS, "{tag}");
                (thread, caller)
            }
        }
    }

    fn granted(result: &SurfaceResult) -> bool {
        matches!(result, SurfaceResult::Ok { value, .. } if value["granted"] == serde_json::json!(true))
    }

    /// Addendum (v4.0 Wave 1 retro): the person clicks Always allow on a kept app card after its
    /// run ended; the run that answer starts uses that app without asking again (through the app
    /// engine and computer_use.request), and only that app. A late Allow once still does not
    /// carry (#5064): its revoke may leave no durable record to check.
    #[tokio::test]
    async fn late_app_approval_admits_that_app_in_the_run_its_answer_starts() {
        let h = Harness::open().await;
        for (tag, full_access, outcome, carried) in [
            ("aa-always", false, "acceptForSession", true),
            ("fa-wake-always", true, "acceptForSession", true),
            ("aa-once", false, "accept", false),
        ] {
            let (thread, asking) = h.asking_run(tag, full_access).await;
            let card = h.kept_card(&thread);
            h.finish(&thread, &asking).await;
            h.answer(&thread, &card, outcome).await;
            let answered = h.caller(&thread, Some(&asking.run_id)).await;
            if !carried {
                assert_eq!(h.cua(&answered).await, ASKS, "{tag}: Allow once stays with its run");
                continue;
            }
            assert_eq!(h.cua(&answered).await, ADMITTED, "{tag}: the approved app");
            let again = h.request(&answered, "com.apple.TextEdit").await;
            assert!(granted(&again), "{tag}: computer_use.request asks again: {again:?}");
            let other = h.request(&answered, "com.apple.Notes").await;
            assert!(
                matches!(other, SurfaceResult::NeedsHuman { .. }),
                "{tag}: another app still asks: {other:?}"
            );
        }
    }

    /// A revoke of the app between the answer and the run it starts wins: nothing carries.
    #[tokio::test]
    async fn late_app_approval_does_not_carry_past_a_revoke() {
        let h = Harness::open().await;
        let (thread, asking) = h.asking_run("aa-revoked", false).await;
        let card = h.kept_card(&thread);
        h.finish(&thread, &asking).await;
        // Another run is going, so the answer waits behind it.
        h.person(&thread, "aa-revoked-busy", "followup").await;
        let busy = h.caller(&thread, Some(&asking.run_id)).await;
        h.answer(&thread, &card, "acceptForSession").await;
        h.host
            .command(Harness::cmd(serde_json::json!({
                "type": "revoke_computer_use_app",
                "reqId": "revoke-textedit",
                "clientRequestId": "revoke-textedit",
                "threadId": thread,
                "app": "com.apple.TextEdit"
            })))
            .await
            .unwrap();
        h.finish(&thread, &busy).await;
        let answered = h.caller(&thread, Some(&busy.run_id)).await;
        assert_eq!(h.cua(&answered).await, ASKS, "revoked after the answer");
    }
}
