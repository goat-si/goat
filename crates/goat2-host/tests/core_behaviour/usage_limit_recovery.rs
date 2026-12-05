use super::*;

const INPUT: &str = "original work for the limited run";
const FUTURE: &str = "2099-01-01T00:00:00.000Z";

#[tokio::test]
async fn only_classified_usage_limit_creates_a_run_bound_card() {
    use goat2_host::engine::{EngineEvent, TurnOutcome};
    let t = setup(manual()).await;
    for (key, class) in [
        ("limited-real", "usage_limit"),
        ("unrelated", "provider_error"),
    ] {
        let id = start_user_thread(&t, key, Some(INPUT)).await;
        eventually("turn started", || running(&t, &id)).await;
        let run = events(&t, &id)
            .into_iter()
            .find_map(|event| match event {
                LogEvent::RunStarted(started) => Some(started.run_id.to_string()),
                _ => None,
            })
            .unwrap();
        let failure = serde_json::from_value(serde_json::json!({
            "class": class, "message": "provider stopped", "code": null,
            "retryable": false, "resetAt": FUTURE
        }))
        .unwrap();
        t.fake.emit(
            &id,
            EngineEvent::TurnFinished {
                turn_id: t.fake.active_turn(&id).unwrap(),
                outcome: TurnOutcome::ProviderFailed { failure },
            },
        );
        eventually("terminal persisted", || count(&t, &id, "run.finished") == 1).await;
        let card = serde_json::to_value(t.host.store().card(&id).unwrap()).unwrap();
        if class == "usage_limit" {
            assert_eq!(card["limitRecovery"]["runId"], run);
            assert_eq!(card["limitRecovery"]["resetAt"], FUTURE);
        } else {
            assert!(
                card.get("limitRecovery")
                    .is_none_or(|value| value.is_null())
            );
            assert_eq!(turns(&t, &id).len(), 1);
        }
    }
}

// The engine event is supplied by a separate lane. Seed the durable result through the same
// store API the host uses, retaining the original input and run created by the real host.
fn limited_run(path: std::path::PathBuf, reset: String, auto: bool) -> (ThreadId, String, String) {
    first_generation(path, move |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "limited", Some(INPUT)).await;
            eventually("original turn started", || running(&t, &id)).await;
            let (run, generation, inputs) = events(&t, &id)
                .into_iter()
                .find_map(|e| match e {
                    LogEvent::RunStarted(r) => Some((r.run_id, r.generation, r.input_ids)),
                    _ => None,
                })
                .unwrap();
            let input = inputs[0].to_string();
            let finished = LogEvent::RunFinished(goat2_contracts::RunFinished {
                initial_recovery: None,
                model_unavailable: None,
                run_id: run.clone(),
                outcome: RunOutcome::Failed,
                stopped_by: None,
                reason: Some("usage_limit".into()),
                token_usage: None,
            });
            let recovery: LogEvent = serde_json::from_value(serde_json::json!({
                "type": "limit_recovery.updated", "runId": run, "generation": generation,
                "previousRequestId": null, "requestId": "seed",
                "recovery": {"runId": run, "generation": generation, "resetAt": reset,
                             "autoResume": auto, "snooze": false, "requestId": "seed"}
            }))
            .unwrap();
            t.host
                .store()
                .append(&id, vec![finished, recovery])
                .unwrap();
            (id, run.to_string(), input)
        })
    })
}

fn request(id: &ThreadId, run: &str, reset: &str, key: &str, action: &str) -> ClientFrame {
    serde_json::from_value(serde_json::json!({
        "type": "update_limit_recovery", "reqId": key, "clientRequestId": key,
        "threadId": id, "expectedRunId": run, "resetAt": reset, "action": action
    }))
    .expect("host must accept the usage-limit recovery command frame")
}

#[tokio::test]
async fn scheduled_recovery_is_bound_to_run_and_cancel_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (id, run, _) = limited_run(dir.path().to_path_buf(), FUTURE.into(), false);
    let path = dir.path().to_path_buf();
    let id1 = id.clone();
    let run1 = run.clone();
    first_generation(path, move |t| {
        Box::pin(async move {
            let card = serde_json::to_value(t.host.store().card(&id1).unwrap()).unwrap();
            assert_eq!(card["limitRecovery"]["runId"], run1);
            assert_eq!(card["limitRecovery"]["resetAt"], FUTURE);
            t.host
                .command(request(&id1, &run1, FUTURE, "schedule", "resume_at_reset"))
                .await
                .unwrap();
            assert_eq!(
                serde_json::to_value(t.host.store().card(&id1).unwrap()).unwrap()["limitRecovery"]
                    ["autoResume"],
                true
            );
            t.host
                .command(request(&id1, &run1, FUTURE, "cancel", "cancel_auto_resume"))
                .await
                .unwrap();
        })
    });
    let t = open_at(dir.path(), None, FakeEngine::new(manual()), 2).await;
    let card = serde_json::to_value(t.host.store().card(&id).unwrap()).unwrap();
    assert_eq!(card["limitRecovery"]["autoResume"], false);
    assert!(turns(&t, &id).is_empty());
}

#[tokio::test]
async fn due_recovery_starts_once_on_restart_with_a_continuation() {
    let dir = tempfile::tempdir().unwrap();
    let reset = chrono::Utc::now() + chrono::Duration::seconds(5);
    let (id, run, input) = limited_run(dir.path().to_path_buf(), reset.to_rfc3339(), true);
    while chrono::Utc::now() < reset {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let resumed_id = id.clone();
    first_generation(dir.path().to_path_buf(), move |t| {
        Box::pin(async move {
            let id = resumed_id;
            eventually("startup resumes the due run", || turns(&t, &id).len() == 1).await;
            tokio::join!(
                t.host.sweep_limit_recovery(),
                t.host.sweep_limit_recovery(),
                t.host.sweep_limit_recovery()
            );
            assert_eq!(turns(&t, &id).len(), 1);
            let accepted: Vec<_> = events(&t, &id)
                .into_iter()
                .filter_map(|e| match e {
                    LogEvent::InputAccepted(i) => Some(i),
                    _ => None,
                })
                .collect();
            assert_eq!(
                accepted
                    .iter()
                    .filter(|i| i.input_id.to_string() == input && i.text == INPUT)
                    .count(),
                1
            );
            let continuations: Vec<_> = accepted
                .iter()
                .filter(|i| i.text == "Continue where you left off.")
                .collect();
            assert_eq!(continuations.len(), 1);
            assert_ne!(continuations[0].input_id.to_string(), input);
            assert_eq!(
                turns(&t, &id)[0],
                vec![continuations[0].input_id.to_string()]
            );
            assert!(
                continuations[0].client_request_id.contains(&run),
                "continuation must carry durable stopped-run provenance"
            );
            let texts: Vec<_> = t
                .fake
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    FakeCall::Turn {
                        thread_id, texts, ..
                    } if thread_id == id => Some(texts),
                    _ => None,
                })
                .collect();
            assert_eq!(texts.len(), 1);
            assert!(
                texts[0]
                    .iter()
                    .any(|text| text.contains("Continue where you left off."))
            );
            assert!(t.fake.finish_turn(&id, "resumed"));
            eventually("continuation finished", || {
                count(&t, &id, "run.finished") == 2
            })
            .await;
        })
    });
    let restarted = open_at(dir.path(), None, FakeEngine::new(manual()), 3).await;
    tokio::join!(
        restarted.host.sweep_limit_recovery(),
        restarted.host.sweep_limit_recovery()
    );
    let accepted = events(&restarted, &id)
        .into_iter()
        .filter_map(|event| match event {
            LogEvent::InputAccepted(input) => Some(input),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(accepted.iter().filter(|i| i.text == INPUT).count(), 1);
    assert_eq!(
        accepted
            .iter()
            .filter(|i| i.text == "Continue where you left off.")
            .count(),
        1
    );
    assert!(turns(&restarted, &id).is_empty());
}

#[tokio::test]
async fn person_snooze_with_same_deadline_survives_recovery_wake() {
    let dir = tempfile::tempdir().unwrap();
    let (id, run, _) = limited_run(dir.path().to_path_buf(), FUTURE.into(), false);
    let t = open_at(dir.path(), None, FakeEngine::new(manual()), 2).await;
    t.host
        .command(request(
            &id,
            &run,
            FUTURE,
            "recovery-snooze",
            "snooze_until_reset",
        ))
        .await
        .unwrap();
    assert_eq!(
        t.host.store().card(&id).unwrap().snoozed_until.as_deref(),
        Some(FUTURE)
    );
    t.host
        .command(ClientFrame::SnoozeThread {
            req_id: "person-snooze".into(),
            client_request_id: "person-snooze".into(),
            thread_id: id.clone(),
            machine: None,
            snoozed_until: FUTURE.into(),
        })
        .await
        .unwrap();
    t.host
        .command(request(&id, &run, FUTURE, "recovery-wake", "wake_now"))
        .await
        .unwrap();
    assert_eq!(
        t.host.store().card(&id).unwrap().snoozed_until.as_deref(),
        Some(FUTURE)
    );
    t.host
        .command(ClientFrame::UnsnoozeThread {
            req_id: "person-unsnooze".into(),
            client_request_id: "person-unsnooze".into(),
            thread_id: id.clone(),
            machine: None,
        })
        .await
        .unwrap();
    assert!(t.host.store().card(&id).unwrap().snoozed_until.is_none());
}

#[tokio::test]
async fn person_unsnooze_withdraws_recovery_snooze() {
    let dir = tempfile::tempdir().unwrap();
    let (id, run, _) = limited_run(dir.path().to_path_buf(), FUTURE.into(), false);
    let t = open_at(dir.path(), None, FakeEngine::new(manual()), 2).await;
    t.host
        .command(request(
            &id,
            &run,
            FUTURE,
            "recovery-snooze-2",
            "snooze_until_reset",
        ))
        .await
        .unwrap();
    t.host
        .command(ClientFrame::UnsnoozeThread {
            req_id: "person-unsnooze-2".into(),
            client_request_id: "person-unsnooze-2".into(),
            thread_id: id.clone(),
            machine: None,
        })
        .await
        .unwrap();
    let card = t.host.store().card(&id).unwrap();
    assert!(card.snoozed_until.is_none());
    assert!(!card.limit_recovery.unwrap().snooze);
    t.host
        .command(request(&id, &run, FUTURE, "recovery-wake-2", "wake_now"))
        .await
        .unwrap();
    assert!(t.host.store().card(&id).unwrap().snoozed_until.is_none());
}

#[tokio::test]
async fn stale_run_cannot_schedule_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let (id, _, _) = limited_run(dir.path().to_path_buf(), FUTURE.into(), false);
    let t = open_at(dir.path(), None, FakeEngine::new(manual()), 2).await;
    assert!(
        t.host
            .command(request(
                &id,
                "stale-run",
                FUTURE,
                "stale",
                "resume_at_reset"
            ))
            .await
            .is_err()
    );
    assert_eq!(
        serde_json::to_value(t.host.store().card(&id).unwrap()).unwrap()["limitRecovery"]["autoResume"],
        false
    );
    assert!(turns(&t, &id).is_empty());
}

#[tokio::test]
async fn cancelled_or_superseded_recovery_never_runs_when_due() {
    let cancel_dir = tempfile::tempdir().unwrap();
    let newer_dir = tempfile::tempdir().unwrap();
    let deadline = chrono::Utc::now() + chrono::Duration::seconds(10);
    let reset = deadline.to_rfc3339();
    let (cancelled, cancelled_run, _) =
        limited_run(cancel_dir.path().to_path_buf(), reset.clone(), true);
    let (newer, _, _) = limited_run(newer_dir.path().to_path_buf(), reset.clone(), true);
    let cancel_host = open_at(cancel_dir.path(), None, FakeEngine::new(manual()), 2).await;
    let newer_host = open_at(newer_dir.path(), None, FakeEngine::new(manual()), 2).await;
    cancel_host
        .host
        .command(request(
            &cancelled,
            &cancelled_run,
            &reset,
            "cancel-before-due",
            "cancel_auto_resume",
        ))
        .await
        .unwrap();
    send(
        &newer_host,
        &newer,
        "superseding-input",
        "new work",
        InputMode::Followup,
    )
    .await;
    eventually("newer turn starts", || running(&newer_host, &newer)).await;
    assert!(
        chrono::Utc::now() < deadline,
        "fixture preparation must finish before reset"
    );
    while chrono::Utc::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::join!(
        cancel_host.host.sweep_limit_recovery(),
        newer_host.host.sweep_limit_recovery()
    );
    assert!(turns(&cancel_host, &cancelled).is_empty());
    assert_eq!(turns(&newer_host, &newer).len(), 1);
    for (t, id) in [(&cancel_host, &cancelled), (&newer_host, &newer)] {
        assert!(!events(t, id).iter().any(
            |e| matches!(e, LogEvent::InputAccepted(i) if i.text == "Continue where you left off.")
        ));
    }
}

#[tokio::test]
async fn pending_session_request_defers_due_recovery_without_losing_its_provenance() {
    use goat2_host::engine::{EngineEvent, TurnOutcome};
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "deferred", Some(INPUT)).await;
    eventually("original turn running", || running(&t, &id)).await;
    let reset = chrono::Utc::now() + chrono::Duration::seconds(10);
    let reset_text = reset.to_rfc3339();
    let run = events(&t, &id)
        .into_iter()
        .find_map(|event| match event {
            LogEvent::RunStarted(started) => Some(started.run_id),
            _ => None,
        })
        .unwrap();
    let failure = serde_json::from_value(serde_json::json!({
        "class": "usage_limit", "message": "limited", "code": null,
        "retryable": false, "resetAt": reset_text
    }))
    .unwrap();
    t.fake.emit(
        &id,
        EngineEvent::TurnFinished {
            turn_id: t.fake.active_turn(&id).unwrap(),
            outcome: TurnOutcome::ProviderFailed { failure },
        },
    );
    eventually("limited run finished", || {
        count(&t, &id, "run.finished") == 1
    })
    .await;
    t.host
        .command(request(
            &id,
            run.as_str(),
            &reset_text,
            "schedule-deferred",
            "resume_at_reset",
        ))
        .await
        .unwrap();
    let recovery = t.host.store().card(&id).unwrap().limit_recovery.unwrap();
    t.fake.emit(
        &id,
        EngineEvent::SessionRequestOpened {
            key: "temporary-approval".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Approve?".into(),
            item: None,
        },
    );
    eventually("session request opened", || {
        !open_requests(&t, &id).is_empty()
    })
    .await;
    let request_id = open_requests(&t, &id)[0].request_id.clone();
    assert!(chrono::Utc::now() < reset, "request must open before reset");
    while chrono::Utc::now() < reset {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    t.host.sweep_limit_recovery().await;
    assert_eq!(
        t.host.store().card(&id).unwrap().limit_recovery.as_ref(),
        Some(&recovery)
    );
    assert_eq!(turns(&t, &id).len(), 1);
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "resolve-guard".into(),
            client_request_id: "resolve-guard".into(),
            thread_id: id.clone(),
            request_id,
            outcome: RequestOutcome::Accept,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    t.host.sweep_limit_recovery().await;
    eventually("recovery runs after request closes", || {
        turns(&t, &id).len() == 2
    })
    .await;
    let continuation = events(&t, &id)
        .into_iter()
        .find_map(|event| match event {
            LogEvent::InputAccepted(input) if input.text == "Continue where you left off." => {
                Some(input)
            }
            _ => None,
        })
        .unwrap();
    assert!(continuation.client_request_id.contains(run.as_str()));
    assert!(
        continuation
            .client_request_id
            .contains(&recovery.request_id)
    );
    assert_eq!(turns(&t, &id)[1], vec![continuation.input_id.to_string()]);
}
