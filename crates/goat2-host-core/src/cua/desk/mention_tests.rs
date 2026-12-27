// Thread-scoped @App / @Window mention admission tests for Issue #4443.

#[test]
fn issue_4443_mentioned_app_admitted_in_respects_person_authoring_revokes_and_exclusions() {
    use crate::gate_log::Selector;

    let tid = ThreadId::new("thr_4443_pure");
    let person_mention = |id: &str, bundle: &str| {
        LogEvent::InputAccepted(goat2_contracts::InputAccepted {
            input_id: goat2_contracts::InputId::new(id),
            from: InputSource::User,
            created_by: Some(Actor::User),
            sender_thread_id: None,
            creation_source: Some(CreationSource::Web),
            text: "check @Grok Bot".into(),
            attachments: Vec::new(),
            context_records: vec![goat2_contracts::ComposerContextRecord::App {
                mention_id: "app_1".into(),
                app_bundle_id: bundle.into(),
                name: Some("Grok Bot".into()),
            }],
            mode: goat2_contracts::InputMode::Followup,
            client_request_id: format!("req-{id}"),
            kind: None,
            source: None,
            request_hash: None,
            model_override: None,
            quoted_message: None,
            starts_run: true, trigger: None,
        })
    };
    let forged_mention = |id: &str,
                          from: InputSource,
                          created_by: Option<Actor>,
                          src: Option<CreationSource>| {
        LogEvent::InputAccepted(goat2_contracts::InputAccepted {
            input_id: goat2_contracts::InputId::new(id),
            from,
            created_by,
            sender_thread_id: None,
            creation_source: src,
            text: "forged @Grok Bot".into(),
            attachments: Vec::new(),
            context_records: vec![goat2_contracts::ComposerContextRecord::App {
                mention_id: "app_forged".into(),
                app_bundle_id: "com.anysphere.sand".into(),
                name: Some("Grok Bot".into()),
            }],
            mode: goat2_contracts::InputMode::Followup,
            client_request_id: format!("req-{id}"),
            kind: None,
            source: None,
            request_hash: None,
            model_override: None,
            quoted_message: None,
            starts_run: true, trigger: None,
        })
    };

    // 1. Non-person / forged mentions are completely ignored.
    let forged_events = [
        forged_mention("f1", InputSource::System, None, None),
        forged_mention(
            "f2",
            InputSource::User,
            Some(Actor::Agent),
            Some(CreationSource::Mcp),
        ),
        forged_mention(
            "f3",
            InputSource::User,
            Some(Actor::User),
            Some(CreationSource::Mcp),
        ),
    ];
    assert!(
        mentioned_app_admitted_in(forged_events.iter(), &tid, "com.anysphere.sand").is_none(),
        "forged/non-person mentions must never admit an app"
    );

    // 2. Excluded apps are never admitted even when mentioned by a person.
    let excl = [person_mention("e1", "com.apple.keychainaccess")];
    assert!(mentioned_app_admitted_in(excl.iter(), &tid, "com.apple.keychainaccess").is_none());

    // 3. Person-authored @App mention admits the app (case-insensitive app_key),
    //    and a subsequent Withdrawn revoke revokes it until re-mentioned.
    let rev_id = attempt_id(&revoke_request_base(&tid, "com.anysphere.sand"), 0);
    let events = [
        person_mention("u1", "com.anysphere.sand"),
        LogEvent::RequestOpened(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: Some(ComputerUseApp {
                app: "com.anysphere.sand".into(),
            }),
            opened_at: None,
            request_id: rev_id.clone(),
            run_id: None,
            item_id: None,
            kind: RequestKind::Approval,
            summary: format!("{REVOKED_PREFIX}com.anysphere.sand"),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        }),
        LogEvent::RequestResolved(goat2_contracts::RequestResolved {
            request_id: rev_id,
            outcome: RequestOutcome::Withdrawn,
            option_id: None,
            text: None,
            answers: None,
        }),
    ];
    assert_eq!(
        mentioned_app_admitted_in(events[..1].iter(), &tid, "COM.ANYSPHERE.SAND").as_deref(),
        Some("com.anysphere.sand")
    );
    assert!(
        mentioned_app_admitted_in(events.iter(), &tid, "com.anysphere.sand").is_none(),
        "Withdrawn revoke must revoke thread mention admission"
    );

    // 4. DeskEvents::keep + witnesses preserves the mention witness across compaction!
    let mut selector = DeskEvents;
    let kept: Vec<LogEvent> = events[..1]
        .iter()
        .filter_map(|e| selector.keep(e))
        .collect();
    assert_eq!(kept.len(), 1);
    let witnesses = selector.witnesses(&tid, &kept, &[true]);
    assert_eq!(
        witnesses,
        vec![true],
        "active mention witness must survive compaction"
    );
    let kept_all: Vec<LogEvent> = events.iter().filter_map(|e| selector.keep(e)).collect();
    let witnesses_revoked = selector.witnesses(&tid, &kept_all, &vec![true; kept_all.len()]);
    assert!(
        !witnesses_revoked[0],
        "revoked mention input can be retired during compaction"
    );
}

#[tokio::test]
async fn issue_4443_host_desk_persists_turn1_app_mention_to_scheduled_wake_and_honors_revoke_and_isolation()
{
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::core::actor::{Msg, NewInput};
    use crate::cua::engine::CuaAppEngine;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.cua_desk = Some(desk.clone());
    let codex = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    codex.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
    let host = Host::open(
        opts,
        Arc::new(store),
        codex.clone(),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();
    host.command(cmd(
        serde_json::json!({"type":"refresh_providers","reqId":"r","clientRequestId":"refresh"}),
    ))
    .await
    .unwrap();

    let engine = CuaAppEngine::new(None, None, desk.clone());
    let wait_run = |tid: ThreadId| {
        let host = host.clone();
        async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(run) = host.runtime_of(&tid).and_then(|rt| rt.active_run) {
                    return run;
                }
                // discipline-allow: test-wall-clock moved unchanged from cua/desk_mention_tests.rs
                assert!(tokio::time::Instant::now() < deadline, "run started");
                // discipline-allow: test-fixed-sleep moved unchanged from cua/desk_mention_tests.rs
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    };
    let mk_ctx = |tid: &ThreadId, run: &RunId| AppCallCtx {
        thread: tid.clone(),
        run_id: run.clone(),
        turn_id: "turn-1".into(),
        cell_id: "c4443".into(),
        call_id: 1,
        target_ref: None,
        binding: None,
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        binding_hints: crate::screen::ScreenBindingHints::default(),
    };

    // Start two FullAccess user threads: tid_a gets Turn 1 @Grok Bot mention, tid_b does not.
    let start_fa = |req: &str, title: &str| {
        let host = host.clone();
        let req = req.to_owned();
        let title = title.to_owned();
        async move {
            host.command(cmd(serde_json::json!({
                "type": "start_thread",
                "reqId": req,
                "clientRequestId": format!("start-{title}"),
                "kind": "user",
                "title": title,
                "runtimeMode": "full-access",
                "modelSelection": {"instanceId": "codex", "model": "m"}
            })))
            .await
            .unwrap()
            .thread_id
            .unwrap()
        }
    };
    let tid_a = start_fa("fa-a", "thread-a").await;
    let tid_b = start_fa("fa-b", "thread-b").await;

    // Turn 1 on tid_a: person sends a message explicitly mentioning @Grok Bot (com.anysphere.sand).
    crate::core::commands::ask(&host, &tid_a, |tx| {
        Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::User,
                created_by: Some(Actor::User),
                sender_thread_id: None,
                creation_source: Some(CreationSource::Web),
                text: "Shut down VMs via @Grok Bot".into(),
                attachments: Vec::new(),
                context_records: vec![goat2_contracts::ComposerContextRecord::App {
                    mention_id: "app_grok".into(),
                    app_bundle_id: "com.anysphere.sand".into(),
                    name: Some("Grok Bot".into()),
                }],
                mode: None,
                client_request_id: "turn1-mention".into(),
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
    .expect("turn 1 accepted");
    let _run1 = wait_run(tid_a.clone()).await;
    // Finish Turn 1 cleanly so Turn 2 (scheduled wake) starts a new run.
    assert!(codex.finish_turn(&tid_a, "turn 1 done"));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while host
        .runtime_of(&tid_a)
        .and_then(|rt| rt.active_run)
        .is_some()
    {
        // discipline-allow: test-wall-clock moved unchanged from cua/desk_mention_tests.rs
        assert!(tokio::time::Instant::now() < deadline, "turn 1 finished");
        // discipline-allow: test-fixed-sleep moved unchanged from cua/desk_mention_tests.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Turn 2 on tid_a: scheduled wake (InputSource::System -> !person_started).
    crate::core::commands::ask(&host, &tid_a, |tx| {
        Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "Scheduled wake: finish draining cc-12".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: "turn2-sched".into(),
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
    .expect("turn 2 scheduled wake accepted");
    let run2 = wait_run(tid_a.clone()).await;
    assert!(!desk.person_started(&tid_a, &run2).await);
    assert!(desk.thread_mentioned_app(&tid_a, "com.anysphere.sand").await);

    // 1. Mentioned app passes approval gate on Turn 2 scheduled wake (fails only because no driver
    //    is configured — NEVER app_needs_approval!).
    let admitted_err = engine
        .call(
            mk_ctx(&tid_a, &run2),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.anysphere.sand"}),
        )
        .await
        .expect_err("no driver configured");
    assert_ne!(
        admitted_err.code(),
        "app_needs_approval",
        "Turn 1 @App mention must remain admitted on Turn 2 scheduled wake: {admitted_err:?}"
    );
    assert_eq!(admitted_err.code(), "computer_use_driver_missing");

    // 2. An app nobody mentioned needs no card either in full access (owner 2026-12-26).
    let unmentioned_err = engine
        .call(
            mk_ctx(&tid_a, &run2),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.iCal"}),
        )
        .await
        .expect_err("no driver attached");
    assert_eq!(unmentioned_err.code(), "computer_use_driver_missing");

    // 3. A mention belongs to its own thread: tid_b does not get tid_a's (its full access admits the
    //    app without one).
    crate::core::commands::ask(&host, &tid_b, |tx| {
        Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "Scheduled wake on thread B".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: "tid-b-sched".into(),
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
    .expect("tid_b wake accepted");
    let run_b = wait_run(tid_b.clone()).await;
    assert!(!desk.thread_mentioned_app(&tid_b, "com.anysphere.sand").await);
    let other_err = engine
        .call(
            mk_ctx(&tid_b, &run_b),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.anysphere.sand"}),
        )
        .await
        .expect_err("no driver attached");
    assert_eq!(other_err.code(), "computer_use_driver_missing");

    // 4. Explicit revoke via HostDesk::revoke durably strips mention admission on tid_a!
    desk.revoke(&tid_a, "com.anysphere.sand").unwrap();
    assert!(
        !desk.thread_mentioned_app(&tid_a, "com.anysphere.sand").await,
        "revoking must clear thread_mentioned_app"
    );
    let revoked_err = engine
        .call(
            mk_ctx(&tid_a, &run2),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.anysphere.sand"}),
        )
        .await
        .expect_err("revoked app must require approval again");
    assert_eq!(revoked_err.code(), "app_needs_approval");
}

#[test]
fn issue_4443_compaction_never_resurrects_revoked_mention_in_multi_app_or_non_retirable_inputs() {
    use crate::gate_log::Selector;

    let tid = ThreadId::new("thr_4443_compact");
    let mk_revoke = |app: &str| {
        let rev_id = attempt_id(&revoke_request_base(&tid, app), 0);
        (
            LogEvent::RequestOpened(RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                computer_use_app: Some(ComputerUseApp {
                    app: app.into(),
                }),
                opened_at: None,
                request_id: rev_id.clone(),
                run_id: None,
                item_id: None,
                kind: RequestKind::Approval,
                summary: format!("{REVOKED_PREFIX}{app}"),
                context: None,
                options: None,
                recommended: None,
                item: None,
                origin: Some(RequestOrigin::Engine),
                expires_at: None,
                secret: None,
                handoff: None,
                code_cell_approval: None,
            }),
            LogEvent::RequestResolved(goat2_contracts::RequestResolved {
                request_id: rev_id,
                outcome: RequestOutcome::Withdrawn,
                option_id: None,
                text: None,
                answers: None,
            }),
        )
    };

    // Case 1: Single person message mentions BOTH @AppA and @AppB, then user revokes @AppA.
    // Compaction keeps the input for @AppB, so it MUST also keep @AppA's Withdrawn revoke pair.
    let multi_input = LogEvent::InputAccepted(goat2_contracts::InputAccepted {
        input_id: goat2_contracts::InputId::new("u_multi"),
        from: InputSource::User,
        created_by: Some(Actor::User),
        sender_thread_id: None,
        creation_source: Some(CreationSource::Web),
        text: "use @AppA and @AppB".into(),
        attachments: Vec::new(),
        context_records: vec![
            goat2_contracts::ComposerContextRecord::App {
                mention_id: "a1".into(),
                app_bundle_id: "com.example.AppA".into(),
                name: Some("AppA".into()),
            },
            goat2_contracts::ComposerContextRecord::App {
                mention_id: "a2".into(),
                app_bundle_id: "com.example.AppB".into(),
                name: Some("AppB".into()),
            },
        ],
        mode: goat2_contracts::InputMode::Followup,
        client_request_id: "req-multi".into(),
        kind: None,
        source: None,
        request_hash: None,
        model_override: None,
        quoted_message: None,
        starts_run: true, trigger: None,
    });
    let (rev_open_a, rev_res_a) = mk_revoke("com.example.AppA");
    let raw = [multi_input, rev_open_a, rev_res_a];
    let mut selector = DeskEvents;
    let kept: Vec<LogEvent> = raw.iter().filter_map(|e| selector.keep(e)).collect();
    let keep_mask = selector.witnesses(&tid, &kept, &vec![true; kept.len()]);
    let compacted: Vec<&LogEvent> = kept
        .iter()
        .zip(keep_mask.iter())
        .filter_map(|(ev, &k)| k.then_some(ev))
        .collect();
    assert!(
        mentioned_app_admitted_in(compacted.iter().copied(), &tid, "com.example.AppA").is_none(),
        "compaction must NEVER resurrect revoked AppA when shared input is retained for AppB"
    );
    assert_eq!(
        mentioned_app_admitted_in(compacted.iter().copied(), &tid, "com.example.AppB").as_deref(),
        Some("com.example.AppB")
    );

    // Case 2: Non-retirable failed/pending InputAccepted(@AppA) followed by retirable Withdrawn
    // revoke -> compaction MUST retain the revoke pair so AppA stays revoked.
    let single_input = LogEvent::InputAccepted(goat2_contracts::InputAccepted {
        input_id: goat2_contracts::InputId::new("u_pending"),
        from: InputSource::User,
        created_by: Some(Actor::User),
        sender_thread_id: None,
        creation_source: Some(CreationSource::Web),
        text: "use @AppA".into(),
        attachments: Vec::new(),
        context_records: vec![goat2_contracts::ComposerContextRecord::App {
            mention_id: "a1".into(),
            app_bundle_id: "com.example.AppA".into(),
            name: Some("AppA".into()),
        }],
        mode: goat2_contracts::InputMode::Followup,
        client_request_id: "req-pending".into(),
        kind: None,
        source: None,
        request_hash: None,
        model_override: None,
        quoted_message: None,
        starts_run: true, trigger: None,
    });
    let (rev_open_2, rev_res_2) = mk_revoke("com.example.AppA");
    let raw2 = [single_input, rev_open_2, rev_res_2];
    let kept2: Vec<LogEvent> = raw2.iter().filter_map(|e| selector.keep(e)).collect();
    // retirable[0] == false (failed/pending run input), while revoke events are retirable.
    let keep_mask2 = selector.witnesses(&tid, &kept2, &[false, true, true]);
    let compacted2: Vec<&LogEvent> = kept2
        .iter()
        .zip(keep_mask2.iter())
        .filter_map(|(ev, &k)| k.then_some(ev))
        .collect();
    assert!(
        mentioned_app_admitted_in(compacted2.iter().copied(), &tid, "com.example.AppA").is_none(),
        "compaction must NEVER resurrect revoked AppA when input is non-retirable"
    );
}
