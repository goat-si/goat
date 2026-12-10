use super::*;

/// `list_bot_work` on the command path, and the capability the host announces with it.
#[tokio::test]
async fn list_bot_work_is_answered_on_the_command_path() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    assert!(
        crate::api::WsHost::serves_bot_work_ledger(&host),
        "host_status.botWorkLedger is on while the watchdog runs"
    );
    let (b, _, card) = worker(&host, "Deploy");
    watchdog::observe(&host, &running(&card), T0);
    let value = crate::api::WsHost::command(
        &host,
        goat2_contracts::ClientFrame::ListBotWork {
            req_id: "r".into(),
            client_request_id: "list-work-1".into(),
            bot_id: b.clone(),
        },
    )
    .await
    .expect("rows");
    let rows = value.bot_work.expect("botWork");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].thread_id.as_ref(), Some(&card.id));
    let missing = crate::api::WsHost::command(
        &host,
        goat2_contracts::ClientFrame::ListBotWork {
            req_id: "r".into(),
            client_request_id: "list-work-2".into(),
            bot_id: BotId::new("no-such-bot"),
        },
    )
    .await;
    assert!(missing.is_err());

    // S5 review R2 P1: with the watchdog off, the ledger (saved by an earlier run with the
    // switch on) stays unread: the capability is false and the command answers no rows.
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    assert!(
        !host.options().bot_watchdog,
        "test_host keeps the switch off"
    );
    {
        assert!(!crate::api::WsHost::serves_bot_work_ledger(&host));
        assert!(crate::api::WsHost::bot_work_rows(&host, &b).is_empty());
        let off = crate::api::WsHost::command(
            &host,
            goat2_contracts::ClientFrame::ListBotWork {
                req_id: "r".into(),
                client_request_id: "list-work-3".into(),
                bot_id: b.clone(),
            },
        )
        .await
        .expect("answered");
        assert_eq!(off.bot_work, Some(Vec::new()), "no rows while switched off");
    }
    host.shutdown().await;
}

/// A worker whose run fails while `RequestKind::UsageLimit` stays open remains `Running` in the
/// work ledger (`waiting_usage_limit: true`), keeps its lane occupied, renders as
/// `BotWorkState::WaitingReset` with `resume_at`, does not trigger false `Stalled` or
/// `SilentDeath` alerts while waiting for reset, and settles normally once the limit clears.
#[tokio::test]
async fn usage_limited_worker_stays_running_as_waiting_reset_until_resumed_or_cleared() {
    use goat2_contracts::{BotWorkState, RequestOutcome, RequestResolved, RunFinished, RunOutcome};
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, _, card) = worker(&host, "Nightly Audit");
    let run_id = RunId::new("run-ul-1");
    let reset_at = "2027-01-15T09:00:00.000Z";
    host.store()
        .append(
            &card.id,
            vec![
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: run_id.clone(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RequestOpened(RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
                    computer_use_app: None,
                    opened_at: Some("2027-01-15T08:30:00.000Z".into()),
                    request_id: RequestId::new("usage_limit:1:run-ul-1"),
                    run_id: None,
                    item_id: None,
                    kind: RequestKind::UsageLimit,
                    summary: "Usage limit reached.".into(),
                    context: None,
                    options: None,
                    recommended: None,
                    item: None,
                    origin: None,
                    expires_at: Some(reset_at.into()),
                    secret: None,
                    handoff: None,
                    code_cell_approval: None,
                }),
            ],
        )
        .unwrap();
    let running_card = host.store().card(&card.id).unwrap();
    watchdog::observe(&host, &running_card, T0);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::WaitingReset);

    // The run fails with the thread-level UsageLimit request still open.
    host.store()
        .append(
            &card.id,
            vec![LogEvent::RunFinished(RunFinished {
                run_id: run_id.clone(),
                outcome: RunOutcome::Failed,
                stopped_by: None,
                reason: Some("Usage limit reached.".into()),
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
    let limited_idle = host.store().card(&card.id).unwrap();
    assert!(limited_idle.active_run_id.is_none());
    watchdog::observe(&host, &limited_idle, T0 + MIN);

    let entry = work_ledger::with(&host, |l| l.entry_for_thread(&card.id).cloned()).unwrap();
    assert_eq!(
        entry.state,
        WorkState::Running,
        "lane stays occupied while waiting for reset"
    );
    assert!(entry.waiting_usage_limit);
    let rows = watchdog::work_rows(&host, &b);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, BotWorkState::WaitingReset);
    assert_eq!(rows[0].resume_at.as_deref(), Some(reset_at));

    // Watchdog tick long past stall threshold must NOT fire Stalled while waiting_usage_limit.
    watchdog::tick(&host, T0 + 2 * HOUR);
    let entry_after_tick =
        work_ledger::with(&host, |l| l.entry_for_thread(&card.id).cloned()).unwrap();
    assert_eq!(entry_after_tick.state, WorkState::Running);
    assert!(!entry_after_tick.stall_alerted);

    // Once the UsageLimit request is withdrawn and a resumed run completes, the worker settles.
    let run_id_2 = RunId::new("run-ul-2");
    host.store()
        .append(
            &card.id,
            vec![
                LogEvent::RequestResolved(RequestResolved {
                    request_id: RequestId::new("usage_limit:1:run-ul-1"),
                    outcome: RequestOutcome::Withdrawn,
                    option_id: None,
                    text: Some("usage limit reset; auto-resuming".into()),
                    answers: None,
                }),
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: run_id_2.clone(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
    let resumed_card = host.store().card(&card.id).unwrap();
    watchdog::observe(&host, &resumed_card, T0 + 2 * HOUR + MIN);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);

    host.store()
        .append(
            &card.id,
            vec![LogEvent::RunFinished(RunFinished {
                run_id: run_id_2,
                outcome: RunOutcome::Completed,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
    let finished_card = host.store().card(&card.id).unwrap();
    watchdog::observe(&host, &finished_card, T0 + 2 * HOUR + 2 * MIN);
    let ended = work_ledger::with(&host, |l| l.entry_for_thread(&card.id).cloned()).unwrap();
    assert_eq!(ended.state, WorkState::Ended);
    assert!(!ended.waiting_usage_limit);
    host.shutdown().await;
}
