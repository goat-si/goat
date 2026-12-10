// Included by desk/tests.rs: one mod tests, so test paths stay cua::desk::tests::*.

/// Owner 2026-12-01 on a real host: a person's send starts a person run (and a thread no
/// person owns, or an input no person typed, does not); a revoke supersedes Always allow,
/// reaches the running engine, leaves no open request and is idempotent.
#[tokio::test]
async fn person_runs_and_a_revoke_on_a_real_host() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        // The run stays active to the end, so its end cannot write to the log between the
        // counts below or close the desk requests the last checks look at.
        Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        })),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let command = |v: serde_json::Value| serde_json::from_value(v).unwrap();
    let t = host
        .command(command(serde_json::json!({
            "type":"start_thread",
            "reqId":"a",
            "clientRequestId":"desk-start",
            "kind":"user",
            "title":"t",
            "modelSelection":{"instanceId":"codex","model":"m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.command(command(
        serde_json::json!({"type":"send_input", "reqId":"b",
        "clientRequestId":"desk-send", "threadId":t, "text":"hi", "mode":"followup"}),
    ))
    .await
    .unwrap();
    let run = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let lines = host.store().read_after(&t, 0).unwrap();
            if let Some(run) = lines.iter().find_map(|l| match &l.event {
                LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                _ => None,
            }) {
                return run;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/desk.rs
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the send started a run");
    let desk = HostDesk::default();
    desk.attach(&host);
    assert!(desk.person_started(&t, &run).await);
    assert!(!desk.person_started(&t, &RunId::new("unseen")).await);

    let card = host.store().card(&t).unwrap();
    let lines = host.store().read_after(&t, 0).unwrap();
    let events: Vec<LogEvent> = lines.iter().map(|l| l.event.clone()).collect();
    assert!(person_started_in(&card, events.iter(), &run));
    // Owner 2026-12-06 (IMG_3251): a person's own message on a bot's top-level thread is
    // person-started like one on their own thread; a bot thread under a parent (a Slack
    // conversation) and a worker never are.
    let mut bot = card.clone();
    bot.kind = ThreadKind::Bot;
    bot.bot_id = Some(goat2_contracts::BotId::new("bot_goat"));
    assert!(person_started_in(&bot, events.iter(), &run));
    let mut bot_child = bot.clone();
    bot_child.parent = Some(goat2_contracts::ParentRef {
        thread_id: ThreadId::new("bot-session"),
        by_item_id: goat2_contracts::ItemId::new("slack-1"),
        wake_policy: Default::default(),
    });
    assert!(!person_started_in(&bot_child, events.iter(), &run));
    let mut worker = card.clone();
    worker.kind = ThreadKind::Worker;
    assert!(!person_started_in(&worker, events.iter(), &run));
    let not_typed_on =
        |card: &ThreadCard, change: &dyn Fn(&mut goat2_contracts::InputAccepted)| {
            let events: Vec<LogEvent> = events
                .iter()
                .cloned()
                .map(|e| match e {
                    LogEvent::InputAccepted(mut i) => {
                        change(&mut i);
                        LogEvent::InputAccepted(i)
                    }
                    other => other,
                })
                .collect();
            person_started_in(card, events.iter(), &run)
        };
    let not_typed =
        |change: &dyn Fn(&mut goat2_contracts::InputAccepted)| not_typed_on(&card, change);
    // The same non-person inputs on the bot's thread (a schedule or wake, an agent's send,
    // a child's report, a merge-back, an MCP send) are not person-started either.
    assert!(!not_typed_on(&bot, &|i| i.from = InputSource::System));
    assert!(!not_typed_on(&bot, &|i| i.from = InputSource::Child {
        thread_id: ThreadId::new("child")
    }));
    assert!(!not_typed_on(&bot, &|i| i.created_by = Some(Actor::Agent)));
    assert!(!not_typed_on(&bot, &|i| i.creation_source = Some(CreationSource::Mcp)));
    assert!(!not_typed_on(&bot, &|i| i.sender_thread_id =
        Some(ThreadId::new("parent"))));
    assert!(!not_typed_on(&bot, &|i| i.kind =
        Some(goat2_contracts::InputKind::MergeBack)));
    // IMG_3251: the person typed to their bot from the phone.
    assert!(not_typed_on(&bot, &|i| i.creation_source = Some(CreationSource::Mobile)));
    assert!(!not_typed(&|i| i.from = InputSource::System));
    assert!(!not_typed(&|i| i.created_by = Some(Actor::Agent)));
    assert!(!not_typed(
        &|i| i.creation_source = Some(CreationSource::Mcp)
    ));
    assert!(!not_typed(
        &|i| i.sender_thread_id = Some(ThreadId::new("parent"))
    ));
    assert!(not_typed(&|i| i.creation_source = Some(CreationSource::Web)));

    // The person's Always allow, then a revoke.
    let app = "com.apple.Keynote";
    let ask = request_id(&t, &run, app);
    let asked = opened_app(ask.clone(), Some(run.as_str()), RequestOrigin::Engine, app);
    host.append(
        &t,
        vec![asked, resolved(ask, RequestOutcome::AcceptForSession)],
    )
    .unwrap();
    assert_eq!(desk.always_allowed_apps(&t).unwrap(), vec![app.to_owned()]);
    assert!(desk.always_allowed(&t, app).await);
    assert_eq!(
        desk.revoke(&t, "COM.APPLE.KEYNOTE").unwrap(),
        Vec::<String>::new()
    );
    assert!(!desk.always_allowed(&t, app).await);
    assert_eq!(
        desk.take_revocations(),
        vec![(t.clone(), "COM.APPLE.KEYNOTE".to_owned())]
    );
    // Same-run revoke supersedes the earlier AcceptForSession on desk.answer() too!
    assert_eq!(desk.answer(&t, &run, app).await, None);
    let count = || host.store().read_after(&t, 0).unwrap().len();
    let before = count();
    assert_eq!(desk.revoke(&t, app).unwrap(), Vec::<String>::new());
    assert_eq!(count(), before, "a second revoke writes nothing");
    let _ = desk.take_revocations();
    assert!(
        host.store().fold(&t).is_none_or(|f| f
            .open_requests
            .iter()
            .all(|r| !is_desk_request(&r.request_id))),
        "the revoke leaves no open request"
    );
    assert_eq!(
        desk.revoke(&ThreadId::new("missing"), app),
        Err(DeskError::NotFound)
    );
    assert!(
        desk.take_revocations().is_empty(),
        "NotFound revoke must not queue a revocation"
    );
}

/// C5-47 host command wiring: list_computer_use_apps (reserved read), revoke_computer_use_app
/// (keyed write, idempotent on absent grant), unknown thread -> not_found / thread_not_found,
/// host_status.computerUseApps (serves_computer_use_apps), and same-run revoke immediately
/// blocking and opening the next approval attempt on the running engine.
#[tokio::test]
async fn c547_commands_and_same_run_revoke_end_to_end() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::cua::engine::CuaAppEngine;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::screen::app_port::{AppBinding, AppCallCtx, AppEngine, AppLimits, AppMethod};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::AgentSurfaceErrorCode;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.cua_desk = Some(desk.clone());
    let host = Host::open(
        opts,
        Arc::new(store),
        // The run this test starts must stay active to the end: an auto-finishing fake turn
        // ends it at a time that depends on scheduling (under --test-threads it landed
        // mid-test), clearing the active run and closing the open desk requests.
        Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        })),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    assert!(host.serves_computer_use_apps());
    host.start(&[]).await.unwrap();
    let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();
    let t = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "s1",
            "clientRequestId": "c547-start",
            "kind": "user",
            "title": "c547",
            "runtimeMode": "approval-required",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.command(cmd(serde_json::json!({
        "type": "send_input",
        "reqId": "s2",
        "clientRequestId": "c547-send",
        "threadId": t,
        "text": "hi",
        "mode": "followup"
    })))
    .await
    .unwrap();
    let run = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let lines = host.store().read_after(&t, 0).unwrap();
            if let Some(run) = lines.iter().find_map(|l| match &l.event {
                LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                _ => None,
            }) {
                return run;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/desk.rs
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("run started");
    // The desk reads the active run from the host's runtime; wait until the host publishes it.
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while host.runtime_of(&t).and_then(|rt| rt.active_run).as_ref() != Some(&run) {
            // discipline-allow: test-fixed-sleep moved unchanged from cua/desk.rs
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the run is published as active");

    // Approve two apps (out of alphabetical order, including one with a long name whose
    // summary gets clamped while computer_use_app keeps the exact identity).
    let long_app = format!("com.example.{}", "a".repeat(200));
    let keynote = "com.apple.Keynote";
    let ask_long = request_id(&t, &run, &long_app);
    let ask_keynote = request_id(&t, &run, keynote);
    host.append(
        &t,
        vec![
            opened_app(
                ask_long.clone(),
                Some(run.as_str()),
                RequestOrigin::Engine,
                &long_app,
            ),
            resolved(ask_long, RequestOutcome::AcceptForSession),
            opened_app(
                ask_keynote.clone(),
                Some(run.as_str()),
                RequestOrigin::Engine,
                keynote,
            ),
            resolved(ask_keynote.clone(), RequestOutcome::AcceptForSession),
        ],
    )
    .unwrap();

    // list_computer_use_apps returns sorted unique ComputerUseApps and reruns on repeat key.
    let list_frame = serde_json::json!({
        "type": "list_computer_use_apps",
        "reqId": "l1",
        "clientRequestId": "c547-list-1",
        "threadId": t
    });
    let listed = host
        .command(cmd(list_frame.clone()))
        .await
        .unwrap()
        .computer_use_apps
        .expect("computerUseApps");
    assert_eq!(listed.thread_id, t);
    let names: Vec<&str> = listed.apps.iter().map(|a| a.app.as_str()).collect();
    assert_eq!(names, vec![keynote, long_app.as_str()]);

    // Conflicting args under the same read key -> idempotency_conflict.
    let conflict = host
        .command(cmd(serde_json::json!({
            "type": "list_computer_use_apps",
            "reqId": "l2",
            "clientRequestId": "c547-list-1",
            "threadId": "other-thread"
        })))
        .await
        .unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");

    // Unknown thread returns not_found / thread_not_found for both list and revoke.
    for (req_id, key, frame) in [
        (
            "nf1",
            "c547-nf-list",
            serde_json::json!({
                "type": "list_computer_use_apps",
                "reqId": "nf1",
                "clientRequestId": "c547-nf-list",
                "threadId": "missing-thread"
            }),
        ),
        (
            "nf2",
            "c547-nf-revoke",
            serde_json::json!({
                "type": "revoke_computer_use_app",
                "reqId": "nf2",
                "clientRequestId": "c547-nf-revoke",
                "threadId": "missing-thread",
                "app": keynote
            }),
        ),
    ] {
        let err = host.command(cmd(frame)).await.unwrap_err();
        assert_eq!(err.code, AgentSurfaceErrorCode::NotFound, "{req_id} {key}");
        assert_eq!(err.reason, "thread_not_found", "{req_id} {key}");
    }

    // Revoke Keynote via the command dispatcher; response lists remaining apps.
    let revoked = host
        .command(cmd(serde_json::json!({
            "type": "revoke_computer_use_app",
            "reqId": "r1",
            "clientRequestId": "c547-revoke-1",
            "threadId": t,
            "app": keynote
        })))
        .await
        .unwrap()
        .computer_use_apps
        .expect("computerUseApps");
    assert_eq!(
        revoked
            .apps
            .iter()
            .map(|a| a.app.as_str())
            .collect::<Vec<_>>(),
        vec![long_app.as_str()]
    );

    // Identical list key reruns and sees the updated list!
    let listed_after = host
        .command(cmd(list_frame))
        .await
        .unwrap()
        .computer_use_apps
        .expect("computerUseApps");
    assert_eq!(
        listed_after
            .apps
            .iter()
            .map(|a| a.app.as_str())
            .collect::<Vec<_>>(),
        vec![long_app.as_str()]
    );

    // Idempotent revoke of an absent grant succeeds without writing new log lines.
    let lines_before = host.store().read_after(&t, 0).unwrap().len();
    let absent = host
        .command(cmd(serde_json::json!({
            "type": "revoke_computer_use_app",
            "reqId": "r2",
            "clientRequestId": "c547-revoke-absent",
            "threadId": t,
            "app": "com.apple.NeverAllowed"
        })))
        .await
        .unwrap()
        .computer_use_apps
        .expect("computerUseApps");
    assert_eq!(
        absent
            .apps
            .iter()
            .map(|a| a.app.as_str())
            .collect::<Vec<_>>(),
        vec![long_app.as_str()]
    );
    assert_eq!(host.store().read_after(&t, 0).unwrap().len(), lines_before);

    // Revoke the long-named app (proving clamped summary does not break revoke!).
    let empty = host
        .command(cmd(serde_json::json!({
            "type": "revoke_computer_use_app",
            "reqId": "r3",
            "clientRequestId": "c547-revoke-long",
            "threadId": t,
            "app": long_app
        })))
        .await
        .unwrap()
        .computer_use_apps
        .expect("computerUseApps");
    assert!(empty.apps.is_empty());

    // Same-run revoke on a running CuaAppEngine backed by the real HostDesk:
    // must NOT re-grant from the pre-revoke AcceptForSession in the log, and MUST open attempt _1.
    assert_eq!(
        host.runtime_of(&t).and_then(|rt| rt.active_run),
        Some(run.clone()),
        "the run is still active"
    );
    let engine = CuaAppEngine::new(None, None, desk.clone());
    let target = serde_json::json!({
        "id": "k1",
        "kind": "app",
        "environmentId": "e",
        "runId": run.as_str(),
        "turnId": "turn-1",
        "generation": 1
    });
    let ctx = AppCallCtx {
        binding_hints: crate::screen::ScreenBindingHints::default(),
        thread: t.clone(),
        run_id: run.clone(),
        turn_id: "turn-1".into(),
        cell_id: "c1".into(),
        call_id: 1,
        binding: Some(AppBinding {
            pid: 42,
            window_id: 100,
        }),
        target_ref: Some(target),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        limits: AppLimits::default(),
    };
    // Pre-bind Keynote on the engine via LaunchApp (LaunchApp checks approved() first!).
    let asked = engine
        .call(
            ctx.clone(),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": keynote}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        asked.code(),
        "app_needs_approval",
        "same-run revoke must invalidate the earlier AcceptForSession on desk.answer()"
    );
    assert!(asked.nothing_sent());
    let attempt_1 = attempt_id(&ask_keynote, 1);
    let opened_attempt_1 = host
        .store()
        .read_after(&t, 0)
        .unwrap()
        .into_iter()
        .any(|l| {
            matches!(
                l.event,
                LogEvent::RequestOpened(o)
                    if o.request_id == attempt_1
                        && o.computer_use_app
                            .as_ref()
                            .is_some_and(|a| a.app == keynote)
            )
        });
    assert!(
        opened_attempt_1,
        "same-run revoke must let ask() open attempt _1 with computer_use_app set"
    );
    // Answering attempt _1 with AllowOnce restores access for this run (fails on missing driver
    // rather than app_needs_approval).
    host.append(&t, vec![resolved(attempt_1, RequestOutcome::Accept)])
        .unwrap();
    let after_reapprove = engine
        .call(
            ctx.clone(),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": keynote}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        after_reapprove.code(),
        "computer_use_driver_missing",
        "post-revoke AllowOnce on attempt _1 must pass the approval gate"
    );

    // P1-2 regression: revoking a same-run AllowOnce (with NO AlwaysAllow in the log) MUST
    // write a Withdrawn revoke record so `desk.answer()` cannot resurrect AllowOnce and
    // `desk.ask()` opens attempt _2; a second revoke is then idempotent (writes nothing).
    let revoked_allow_once = host
        .command(cmd(serde_json::json!({
            "type": "revoke_computer_use_app",
            "reqId": "r4",
            "clientRequestId": "c547-revoke-allow-once",
            "threadId": t,
            "app": keynote
        })))
        .await
        .unwrap()
        .computer_use_apps
        .expect("computerUseApps");
    assert!(revoked_allow_once.apps.is_empty());
    let asked_again = engine
        .call(
            ctx,
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": keynote}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        asked_again.code(),
        "app_needs_approval",
        "revoking a same-run AllowOnce without AlwaysAllow must block the next call"
    );
    assert!(asked_again.nothing_sent());
    let attempt_2 = attempt_id(&ask_keynote, 2);
    assert!(
        host.store().read_after(&t, 0).unwrap().into_iter().any(
            |l| matches!(l.event, LogEvent::RequestOpened(o) if o.request_id == attempt_2)
        ),
        "revoking AllowOnce must allow ask() to open attempt _2"
    );
    let count_before_repeat = host.store().read_after(&t, 0).unwrap().len();
    host.command(cmd(serde_json::json!({
        "type": "revoke_computer_use_app",
        "reqId": "r5",
        "clientRequestId": "c547-revoke-allow-once-repeat",
        "threadId": t,
        "app": keynote
    })))
    .await
    .unwrap();
    assert_eq!(
        host.store().read_after(&t, 0).unwrap().len(),
        count_before_repeat,
        "second revoke after AllowOnce was revoked writes nothing"
    );

    // P1-1 overflow regression: overflowing HostDesk's pending revocation queue sets
    // `take_revoke_all()` fail-closed instead of silently dropping pending revocations.
    for i in 0..4100 {
        desk.queue_revocation(&t, &format!("com.example.app{i}"));
    }
    assert!(
        desk.take_revoke_all(),
        "queue overflow must signal fail-closed cache reset"
    );
    assert!(!desk.take_revoke_all(), "take_revoke_all resets once read");
}
