use super::*;
use crate::bot::{HostBots as _, chat_tabs::bot_chat_tab, notes, registry, work_ledger};
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use goat2_contracts::{BotChatTabAction, BotId, BotRole, LogEvent, NotifyKind, UserNotified};
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::sync::Arc;

pub(super) async fn desk() -> (tempfile::TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let host = open(&dir).await;
    (dir, host)
}
async fn open(dir: &tempfile::TempDir) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut options = HostOptions::new(
        dir.path().to_owned(),
        0,
        "fixture".into(),
        "/local-only".into(),
    );
    options.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open(
        options,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.bot_services().pool_switch.set(false).unwrap();
    host.start(&[]).await.unwrap();
    host
}

pub(super) fn roster() -> BTreeMap<String, String> {
    BTreeMap::from([("A/goat".to_owned(), "goat".to_owned())])
}

#[tokio::test]
async fn complete_history_stages_inert_and_activates_once() {
    let (src, a) = desk().await;
    let (dst, b) = desk().await;
    let main = a.bot(&BotId::new("goat")).unwrap();
    let original = b.bot(&main.bot_id).unwrap();
    let member = registry::create_bot(
        &a,
        "Member".into(),
        "purpose".into(),
        main.face.clone(),
        main.default_model_selection.clone(),
        BotRole::Member,
    )
    .unwrap();
    let tab = bot_chat_tab(
        &a,
        &member.bot_id,
        BotChatTabAction::Open {
            title: Some("Other chat".into()),
            model_selection: None,
        },
    )
    .await
    .unwrap()
    .thread_id
    .unwrap();
    bot_chat_tab(
        &a,
        &member.bot_id,
        BotChatTabAction::Close {
            thread_id: tab.clone(),
        },
    )
    .await
    .unwrap();
    let canary = "archive-fixture-secret-value";
    let _guard = a.approval_values().register(canary).unwrap();
    let text = "long chat".repeat(2500);
    for chunk in 0..9 {
        a.store()
            .append(
                &tab,
                (0..32)
                    .map(|i| {
                        LogEvent::UserNotified(UserNotified {
                            work: None,
                            run_id: None,
                            kind: NotifyKind::Result,
                            text: if chunk + i == 0 {
                                text.clone()
                            } else {
                                format!("{chunk}-{i} {canary}")
                            },
                            source: None,
                            stall: None,
                            webhook: None,
                        })
                    })
                    .collect(),
            )
            .unwrap();
    }
    let file = notes::canonical_notes_path(src.path(), member.bot_id.as_str());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, "remember this").unwrap();
    work_ledger::stop(
        &a,
        &member.bot_id,
        "held",
        chrono::Utc::now().timestamp_millis(),
    )
    .unwrap();
    let mut bots = roster();
    let key = format!("A/{}", member.bot_id);
    bots.insert(key.clone(), member.bot_id.to_string());
    let bytes = export(&a, &bots).await.unwrap();
    assert_eq!(bytes, export(&a, &bots).await.unwrap());
    let wire = std::str::from_utf8(&bytes).unwrap();
    assert!(!wire.contains(canary) && !wire.contains("/local-only"));
    let map = stage(&b, "move", &bytes).await.unwrap();
    assert_eq!(stage(&b, "move", &bytes).await.unwrap(), map);
    assert_ne!(map["A/goat"], "goat");
    let id = BotId::new(&map[&key]);
    assert!(b.bot(&id).is_none());
    assert_eq!(b.store().cards().len(), 1);
    activate(&b, "move").await.unwrap();
    activate(&b, "move").await.unwrap();
    assert_eq!(b.bot(&original.bot_id).unwrap(), original);
    let restored = b.bot(&id).unwrap();
    assert_eq!(
        restored.last_closed_chat(),
        Some(&restored.chat_tabs[0].thread_id)
    );
    let lines = b
        .store()
        .read_after(restored.last_closed_chat().unwrap(), 0)
        .unwrap();
    let replies: Vec<_> = lines
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::UserNotified(n) => Some(&n.text),
            _ => None,
        })
        .collect();
    assert_eq!(replies.len(), 288);
    assert_eq!(replies[0], &text);
    assert_eq!(
        std::fs::read_to_string(notes::canonical_notes_path(dst.path(), id.as_str())).unwrap(),
        "remember this"
    );
    assert!(work_ledger::with(&b, |book| book
        .stops
        .iter()
        .any(|s| s.bot_id == id && s.work_key == "held")));
    a.shutdown().await;
    b.shutdown().await;
}

/// Work an older sender left queued is not released while its transfer is unfinished: a crash
/// before the receipt leaves the bot registered, and the resumed activation must still match.
#[tokio::test]
async fn an_interrupted_activation_resumes_before_queued_work_is_released() {
    use crate::bot::watchdog;
    use crate::bot::work_ledger::{WorkOrigin, WorkRequest, WorkState};
    let (_src, a) = desk().await;
    let (_dst, b) = desk().await;
    let request = WorkRequest {
        bot_id: BotId::new("goat"),
        work_key: "compare".into(),
        target_machine: None,
        task: "do compare".into(),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: None,
        remote: false,
    };
    work_ledger::change(&a, |l| {
        l.request(request, 100);
        l.entries[0].state = WorkState::Queued;
    })
    .unwrap();
    let bytes = export(&a, &roster()).await.unwrap();
    let map = stage(&b, "move", &bytes).await.unwrap();
    activate(&b, "move").await.unwrap();
    let id = BotId::new(&map["A/goat"]);
    assert!(b.bot(&id).is_some());
    let state = || work_ledger::with(&b, |l| l.entries[0].state);

    let receipt = operation_dir(&b, "move", false).unwrap().join("active");
    std::fs::remove_file(&receipt).unwrap();
    watchdog::reconcile(&b, 200);
    watchdog::tick(&b, 200);
    assert_eq!(state(), WorkState::Queued);
    activate(&b, "move").await.unwrap();
    assert!(receipt.exists());
    watchdog::tick(&b, 300);
    assert_eq!(state(), WorkState::Running);
    a.shutdown().await;
    b.shutdown().await;
}

/// A local start without a worker cannot move to another Hub. One that never gets its worker stops
/// blocking the move once the watchdog gives it up.
#[tokio::test]
async fn work_that_never_started_does_not_block_a_move_for_good() {
    use crate::bot::watchdog;
    use crate::bot::work_ledger::{DEFAULT_STALL_MS, WorkOrigin, WorkRequest};
    let (_src, a) = desk().await;
    let request = WorkRequest {
        bot_id: BotId::new("goat"),
        work_key: "compare".into(),
        target_machine: None,
        task: "do compare".into(),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: None,
        remote: false,
    };
    work_ledger::admit(&a, request, 100).unwrap();
    assert!(export(&a, &roster()).await.is_err());
    watchdog::tick(&a, 100 + DEFAULT_STALL_MS);
    let bytes = export(&a, &roster()).await.unwrap();
    // Its undelivered notice moves with the task, and a repeated activation still matches.
    let (_dst, b) = desk().await;
    stage(&b, "move", &bytes).await.unwrap();
    activate(&b, "move").await.unwrap();
    let receipt = operation_dir(&b, "move", false).unwrap().join("active");
    std::fs::remove_file(receipt).unwrap();
    activate(&b, "move").await.unwrap();
    let told: Vec<_> = work_ledger::with(&b, |l| {
        (l.outbox.iter())
            .filter_map(|o| watchdog::bot_text(&o.notice))
            .collect()
    });
    assert!(
        matches!(&told[..], [t] if t.ends_with("Task: do compare")),
        "{told:?}"
    );
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn reject_missing_history_corruption_and_operation_reuse() {
    let (_src, a) = desk().await;
    let (_dst, b) = desk().await;
    let bytes = export(&a, &roster()).await.unwrap();
    assert!(stage(&b, "move", &bytes[..bytes.len() - 1]).await.is_err());
    assert!(activate(&b, "move").await.is_err());
    stage(&b, "move", &bytes).await.unwrap();
    let mut changed = roster();
    changed.insert("elsewhere/other".into(), "missing".into());
    assert!(export(&a, &changed).await.is_err());
    let other = BTreeMap::from([("elsewhere/goat".into(), "goat".into())]);
    assert!(
        stage(&b, "move", &export(&a, &other).await.unwrap())
            .await
            .is_err()
    );
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn receipts_attachments_queue_claims_and_bound_timers_survive_two_moves() {
    use crate::scheduled_tasks::CreateTaskRequest;
    use goat2_contracts::{
        InputAccepted, InputId, RunAccepted, RunFinished, RunId, RunOutcome, RunStarted,
    };
    let (src, a) = desk().await;
    let (dst, b) = desk().await;
    let original = a.bot(&BotId::new("goat")).unwrap();
    let id = &original.session_thread_id;
    let data = b"attachment body";
    let reference = a.store().put_blob(id, "one.txt", data).unwrap();
    let input = |key: &str| {
        serde_json::from_value::<InputAccepted>(serde_json::json!({
        "inputId":key,"clientRequestId":format!("receipt-{key}"),"from":{"kind":"user"},"mode":"followup","text":format!("message {key}"),
        "attachments":[{"type":"file","id":"one","name":"one.txt","mimeType":"text/plain","sizeBytes":data.len(),"blob":reference}]
    })).unwrap()
    };
    let run = RunId::new("run_done");
    let long_reply = "가나다".repeat(10_000);
    let item=serde_json::from_value::<goat2_contracts::ItemCompleted>(serde_json::json!({
        "runId":run,"item":{"id":"answer","threadId":id,"runId":run,"ordinal":1,"status":"completed",
        "updatedAt":"2026-12-10T00:00:00Z","type":"assistant_message","messageId":"msg","text":long_reply,
        "providerThreadId":"private-provider-session","streaming":false}
    })).unwrap();
    a.store()
        .append(
            id,
            vec![
                LogEvent::InputAccepted(input("completed")),
                LogEvent::RunStarted(RunStarted {
                    run_id: run.clone(),
                    input_ids: vec![InputId::new("completed")],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunAccepted(RunAccepted {
                    run_id: run.clone(),
                    engine_turn_ref: None,
                    actual_execution: None,
                }),
                LogEvent::ItemCompleted(Box::new(item)),
                LogEvent::RunFinished(RunFinished {
                    run_id: run,
                    outcome: RunOutcome::Completed,
                    reason: None,
                    stopped_by: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
                LogEvent::InputAccepted(input("pending")),
            ],
        )
        .unwrap();
    // The session goes cold before it moves: the answer's blob is packed and the history sealed,
    // the attachment stays a loose file, and the move below must carry both byte for byte.
    let cold = a
        .store()
        .compact_cold_thread(
            id,
            &crate::store::ColdPolicy {
                min_idle: std::time::Duration::ZERO,
                archived_min_idle: std::time::Duration::ZERO,
                seal_min_log_bytes: 1024,
            },
        )
        .unwrap();
    assert_eq!(
        (cold.blobs_packed, cold.loose_files_removed),
        (1, 1),
        "{cold:?}"
    );
    assert!(cold.log_sealed, "{cold:?}");
    assert!(
        src.path()
            .join("threads")
            .join(id.as_str())
            .join(&reference.path)
            .exists()
    );
    let mut claims = ProactiveClaimLog {
        version: 1,
        ..Default::default()
    };
    claims.claimed_firings.insert("one".into(), 55);
    claims.unclaimed_causes.insert("snooze".into(), 66);
    checkpoint::write_claim_log_atomic(&checkpoint::claim_file_path(src.path(), "goat"), &claims)
        .unwrap();
    let timer = a
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            title: "Daily".into(),
            prompt: "Check in".into(),
            bound_thread_id: Some(id.to_string()),
            project_id: "source-only".into(),
            creator_cwd: Some("/local-only".into()),
            ..Default::default()
        })
        .unwrap();
    let bytes = export(&a, &roster()).await.unwrap();
    assert!(
        !std::str::from_utf8(&bytes)
            .unwrap()
            .contains("private-provider-session")
    );
    let mut bad = decode(&bytes).unwrap();
    let hex = bad.blobs.values_mut().next().unwrap();
    hex.replace_range(..2, "00");
    assert!(
        stage(&b, "corrupt", &canonical(&bad).unwrap())
            .await
            .is_err()
    );
    let map = stage(&b, "to-b", &bytes).await.unwrap();
    assert!(b.scheduled_tasks().list_tasks(None).unwrap().is_empty());
    activate(&b, "to-b").await.unwrap();
    let dest = b.bot(&BotId::new(&map["A/goat"])).unwrap();
    let timers = b.scheduled_tasks().list_tasks(None).unwrap();
    assert_eq!(timers.len(), 1);
    assert_eq!(
        timers[0].bound_thread_id.as_deref(),
        Some(dest.session_thread_id.as_str())
    );
    assert_eq!(timers[0].next_run_at, timer.next_run_at);
    assert_eq!(
        checkpoint::read_claim_log(&checkpoint::claim_file_path(
            dst.path(),
            dest.bot_id.as_str()
        ))
        .unwrap(),
        claims
    );
    let returned = stage(&a, "back", &export(&b, &map).await.unwrap())
        .await
        .unwrap();
    activate(&a, "back").await.unwrap();
    let back = a.bot(&BotId::new(&returned["A/goat"])).unwrap();
    assert_ne!(back.session_thread_id, *id);
    let fold = a.store().fold(&back.session_thread_id).unwrap();
    assert_eq!(fold.queued_inputs.len(), 1);
    assert_eq!(fold.queued_inputs[0].input_id.as_str(), "pending");
    assert_eq!(
        a.store()
            .read_blob(
                &back.session_thread_id,
                fold.queued_inputs[0].attachments[0].blob.as_ref().unwrap()
            )
            .unwrap(),
        data
    );
    let lines = a.store().read_after(&back.session_thread_id, 0).unwrap();
    let full = lines
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::ItemCompleted(i) => i.blob.as_ref(),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        a.store().read_blob(&back.session_thread_id, full).unwrap(),
        long_reply.as_bytes()
    );
    assert_eq!(lines.iter().filter(|l|matches!(&l.event,LogEvent::InputAccepted(i) if i.client_request_id=="receipt-completed")).count(),1);
    assert!(
        a.store()
            .card(&back.session_thread_id)
            .unwrap()
            .engine_ref
            .is_none()
    );
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn partial_activation_resumes_without_overwriting_a_local_file() {
    let (_src, a) = desk().await;
    let (dst, b) = desk().await;
    let bytes = export(&a, &roster()).await.unwrap();
    let map = stage(&b, "resume", &bytes).await.unwrap();
    let path = dst
        .path()
        .join("bots")
        .join(format!("{}.json", map["A/goat"]));
    std::fs::write(&path, b"local file").unwrap();
    assert!(activate(&b, "resume").await.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"local file");
    let count = b.store().cards().len();
    b.shutdown().await;
    drop(b);
    std::fs::remove_file(&path).unwrap();
    let b = open(&dst).await;
    assert_eq!(stage(&b, "resume", &bytes).await.unwrap(), map);
    activate(&b, "resume").await.unwrap();
    assert_eq!(b.store().cards().len(), count);
    assert!(b.bot(&BotId::new(&map["A/goat"])).is_some());
    a.shutdown().await;
    b.shutdown().await;
}

fn channel_source(a: &Host) -> (BotProfile, Box<goat2_contracts::ThreadCreated>) {
    a.set_machine(goat2_contracts::MachineRef {
        node_id: "source".into(),
        name: "Source".into(),
    });
    let main = a.bot(&BotId::new("goat")).unwrap();
    let LogEvent::ThreadCreated(created) = a
        .store()
        .read_after(&main.session_thread_id, 0)
        .unwrap()
        .remove(0)
        .event
    else {
        panic!("missing main header")
    };
    (main, created)
}

#[tokio::test]
async fn channel_receipts_stay_scoped_and_inert_across_moves() {
    let (src, a) = desk().await;
    let (_dst, b) = desk().await;
    let (_, created) = channel_source(&a);
    let local = ThreadId::new(format!("{AUTOMATION_THREAD_PREFIX}22"));
    assert!(!history::channel(&local));
    let thread = ThreadId::new("thr_telegram_bound");
    a.store().create(&thread, *created).unwrap();
    let folder = src.path().join("channels/telegram");
    std::fs::create_dir_all(&folder).unwrap();
    {
        let path = folder.join("state.sqlite");
        drop(
            goat2_host_channels::telegram::config_store::TelegramConfigStore::open(&path).unwrap(),
        );
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch("INSERT INTO telegram_conversations(connection_id,conversation_key,thread_id,notified_seq,created_at_ms,chat_id)
            VALUES('conn','conv','thr_telegram_bound',1,5,'123');
            INSERT INTO telegram_outbox(outbox_id,connection_id,idempotency_key,status,telegram_message_id,lease_seq,chat_id,text,attempts,max_attempts,next_attempt_at_ms,created_at_ms,updated_at_ms) VALUES
            ('1','conn','reply:thr_telegram_bound:1#0','delivered',123,1,'123','private-body',1,2,0,5,6),
            ('2','conn','reply:thr_telegram_other:1#0','ambiguous',456,1,'123','private-body',1,2,0,5,6);").unwrap();
    }
    let bytes = export(&a, &roster()).await.unwrap();
    let payload = std::str::from_utf8(&bytes).unwrap();
    assert!(!payload.contains("thr_telegram_other"));
    assert!(!payload.contains("private-body"));
    let mut unsafe_copy = decode(&bytes).unwrap();
    let member = unsafe_copy.bots.get_mut("A/goat").unwrap();
    let binding = member.channels.get_mut(&thread).unwrap();
    binding.receipts.clear();
    binding.source_thread = local;
    assert!(unsafe_copy.mapping("legacy").is_err());
    let map = stage(&b, "channel-b", &bytes).await.unwrap();
    activate(&b, "channel-b").await.unwrap();
    let bindings = channels::references(&b, &BotId::new(&map["A/goat"])).unwrap();
    assert_eq!(bindings.len(), 1);
    let (key, reference) = bindings.first_key_value().unwrap();
    assert!(!history::channel(key));
    let bot = b.bot(&BotId::new(&map["A/goat"])).unwrap();
    let session = bot.session_thread_id;
    assert_eq!(
        b.store().card(key).unwrap().parent.map(|p| p.thread_id),
        Some(session)
    );
    assert_eq!(reference.receipts.len(), 1);
    assert_eq!(reference.receipts[0].external_id.as_deref(), Some("123"));
    let next = stage(&a, "channel-a", &export(&b, &map).await.unwrap())
        .await
        .unwrap();
    activate(&a, "channel-a").await.unwrap();
    let bindings = channels::references(&a, &BotId::new(&next["A/goat"])).unwrap();
    assert!(bindings.first_key_value().unwrap().1 == reference);
    let returned = a
        .bot(&BotId::new(&next["A/goat"]))
        .unwrap()
        .session_thread_id;
    assert_eq!(
        a.store()
            .card(bindings.first_key_value().unwrap().0)
            .unwrap()
            .parent
            .map(|p| p.thread_id),
        Some(returned)
    );
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn rejects_execution_metadata_and_scopes_ledger_retries_to_mapped_chats() {
    let (_src, a) = desk().await;
    let (_dst, b) = desk().await;
    let main = a.bot(&BotId::new("goat")).unwrap();
    let id = &main.session_thread_id;
    work_ledger::change(&a, |l| {
        l.remote_settled.push(format!("key:{id}:done"));
        l.remote_settled.push("key:other:private".into());
        l.block(
            &BotId::new("unrelated"),
            "private",
            chrono::Utc::now().timestamp_millis(),
        );
    })
    .unwrap();
    let bytes = export(&a, &roster()).await.unwrap();
    assert!(!std::str::from_utf8(&bytes).unwrap().contains("private"));
    let mut payload: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let chat = &mut payload["bots"]["A/goat"]["chats"][0];
    chat["last"] = 2.into();
    let header = a.store().read_after(id, 0).unwrap().remove(0);
    let injected = goat2_contracts::LogLine::new(2, header.at, header.event);
    chat["lines"] = serde_json::json!([injected]);
    assert!(
        stage(&b, "injected", &canonical(&payload).unwrap())
            .await
            .is_err()
    );
    assert!(activate(&b, "injected").await.is_err());
    let map = stage(&b, "good", &bytes).await.unwrap();
    activate(&b, "good").await.unwrap();
    let new = b.bot(&BotId::new(&map["A/goat"])).unwrap();
    assert!(work_ledger::with(&b, |l| l.remote_request_settled(
        &format!("key:{}:done", new.session_thread_id)
    )));
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn replica_checks_do_not_publish_a_second_copy_per_revision() {
    let (_src, a) = desk().await;
    let (dst, b) = desk().await;
    let bytes = export(&a, &roster()).await.unwrap();
    for revision in ["copy-1", "copy-2"] {
        let rows = verify_replica(&b, revision, &bytes).await.unwrap();
        assert!(rows.contains_key("A/goat"));
        assert!(!dst.path().join("hub-archives").exists());
    }
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn incidental_notifications_cannot_win_a_fleet_election() {
    use crate::bot::auto_hub::rank;
    use goat2_contracts::NotificationSource;
    let (_dir, host) = desk().await;
    let chat = host.bot(&BotId::new("goat")).unwrap().session_thread_id;
    for (kind, source) in [
        (NotifyKind::Result, NotificationSource::Fixed),
        (NotifyKind::Result, NotificationSource::Fallback),
        (NotifyKind::Notice, NotificationSource::Session),
        (NotifyKind::Ack, NotificationSource::Session),
    ] {
        host.store()
            .append(
                &chat,
                vec![LogEvent::UserNotified(UserNotified {
                    work: None,
                    run_id: None,
                    kind,
                    text: "Service notice".into(),
                    source: Some(source),
                    stall: None,
                    webhook: None,
                })],
            )
            .unwrap();
    }
    assert_eq!(
        rank::activity(&host, roster()).await.unwrap(),
        rank::Rank::default()
    );
    host.store()
        .append(
            &chat,
            vec![LogEvent::UserNotified(UserNotified {
                work: None,
                run_id: None,
                kind: NotifyKind::Result,
                text: "Session answer".into(),
                source: Some(NotificationSource::Session),
                stall: None,
                webhook: None,
            })],
        )
        .unwrap();
    assert!(rank::activity(&host, roster()).await.unwrap().main > 0);
    host.shutdown().await;
}

#[tokio::test]
async fn cleared_session_keeps_its_boundary_on_the_destination() {
    let (_src, a) = desk().await;
    let (_dst, b) = desk().await;
    let id = a.bot(&BotId::new("goat")).unwrap().session_thread_id;
    let reply = |text: &str| {
        LogEvent::UserNotified(UserNotified {
            work: None,
            run_id: None,
            kind: NotifyKind::Result,
            text: text.into(),
            source: Some(goat2_contracts::NotificationSource::Session),
            stall: None,
            webhook: None,
        })
    };
    a.store()
        .append(
            &id,
            vec![
                reply("Earlier"),
                LogEvent::SessionCleared(goat2_contracts::SessionCleared {
                    reason: Default::default(),
                    cleared_by: Some(goat2_contracts::Actor::User),
                }),
                reply("Later"),
            ],
        )
        .unwrap();
    let mapped = stage(&b, "clear", &export(&a, &roster()).await.unwrap())
        .await
        .unwrap();
    activate(&b, "clear").await.unwrap();
    let chat = b
        .bot(&BotId::new(&mapped["A/goat"]))
        .unwrap()
        .session_thread_id;
    let log = b.store().read_after(&chat, 0).unwrap();
    let tail: Vec<_> = log
        .iter()
        .rev()
        .take_while(|l| !matches!(l.event, LogEvent::SessionCleared(_)))
        .filter_map(|l| match &l.event {
            LogEvent::UserNotified(n) => Some(n.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(tail, ["Later"]);
    assert_eq!(
        log.iter()
            .filter(|l| matches!(l.event, LogEvent::UserNotified(_)))
            .count(),
        2
    );
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn intermediate_archive_can_replicate_but_cannot_install_as_a_live_roster() {
    let (_src, a) = desk().await;
    let (_dst, b) = desk().await;
    let main = a.bot(&BotId::new("goat")).unwrap();
    let member = registry::create_bot(
        &a,
        "Member".into(),
        "purpose".into(),
        main.face.clone(),
        main.default_model_selection.clone(),
        BotRole::Member,
    )
    .unwrap();
    let mut bots = roster();
    bots.insert(format!("A/{}", member.bot_id), member.bot_id.to_string());
    let mut m = decode(&export(&a, &bots).await.unwrap()).unwrap();
    m.bots
        .get_mut(&format!("A/{}", member.bot_id))
        .unwrap()
        .profile
        .archived_at = Some("2026-12-14T00:00:00Z".into());
    let data = canonical(&m).unwrap();
    verify_replica(&b, "copy", &data).await.unwrap();
    assert!(verify_candidate(&b, "copy", &data).await.is_err());
    assert!(
        stage(&b, "pending", &data).await.is_err(),
        "staged archived mapped member"
    );
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn auto_hub_orphan_channels_do_not_poison_replication() {
    let (src, a) = desk().await;
    let (_dst, b) = desk().await;
    let (main, created) = channel_source(&a);
    let slack = ThreadId::new("thr_slack_orphan");
    a.store().create(&slack, *created.clone()).unwrap();
    let folder = src.path().join("channels/slack");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("state.sqlite");
    drop(goat2_host_channels::slack::conversations::SlackConversationStore::open(&path).unwrap());
    rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TABLE slack_managed_conversations (
        thread_id TEXT PRIMARY KEY, connection_id TEXT NOT NULL, reply_address_json TEXT NOT NULL, notified_seq INTEGER NOT NULL
    )").unwrap();
    let verify = async |op: &str| {
        let bytes = export(&a, &roster()).await.unwrap();
        let archive = decode(&bytes).unwrap();
        let member = &archive.bots["A/goat"];
        assert!(member.channels.is_empty());
        assert_eq!(member.chats.len(), 1);
        assert_eq!(member.chats[0].id, main.session_thread_id);
        assert_eq!(
            verify_replica(&b, op, &bytes)
                .await
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            roster().keys().collect::<Vec<_>>()
        );
        assert!(a.store().card(&slack).is_some());
    };
    verify("missing-row").await;
    for id in ["thr_discord_missing", "thr_telegram_missing"] {
        a.store()
            .create(&ThreadId::new(id), *created.clone())
            .unwrap();
    }
    verify("missing-db").await;
    let discord = src.path().join("channels/discord");
    std::fs::create_dir_all(&discord).unwrap();
    let wal = discord.join("state.sqlite-wal");
    std::fs::write(&wal, b"incomplete").unwrap();
    assert_eq!(
        export(&a, &roster()).await.unwrap_err(),
        "unsafe channel state"
    );
    std::fs::remove_file(wal).unwrap();
    std::fs::hard_link(&path, folder.join("alias")).unwrap();
    #[cfg(any(unix, windows))]
    assert_eq!(
        export(&a, &roster()).await.unwrap_err(),
        "linked channel state"
    );
    std::fs::remove_file(folder.join("alias")).unwrap();
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch("DROP TABLE slack_conversations")
        .unwrap();
    assert_eq!(
        export(&a, &roster()).await.unwrap_err(),
        "cannot read channel mapping"
    );
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn auto_hub_idle_provider_switch_roundtrips_after_restart_without_replay() {
    use serde_json::json;
    let (src, a) = desk().await;
    let (_dst, b) = desk().await;
    let bot = a.bot(&BotId::new("goat")).unwrap();
    let id = bot.session_thread_id;
    let old = a.store().card(&id).unwrap().engine;
    let target: goat2_contracts::ModelSelection = serde_json::from_value(json!({
        "instanceId":"other-provider", "model":"chosen",
        "options":[{"id":"reasoningEffort","value":"high"},{"id":"persistenceMode","value":true}]
    }))
    .unwrap();
    let events: Vec<LogEvent> = serde_json::from_value(json!([
        {"type":"input.accepted","inputId":"one","clientRequestId":"one","from":{"kind":"user"},
         "mode":"followup","text":"earlier message","attachments":[]},
        {"type":"run.started","runId":"r1","inputIds":["one"],"generation":1,
         "engineRef":{"driver":"codex","id":"source-native-session"}},
        {"type":"run.accepted","runId":"r1"},
        {"type":"input.delivered","inputId":"one","runId":"r1","as":"turn","outcome":"accepted"},
        {"type":"run.finished","runId":"r1","outcome":"completed"},
        {"type":"provider.switched","contextHandoffId":"source-only-handoff",
         "providerInstanceId":target.instance_id,"modelSelection":target,
         "fromProviderInstanceId":old.provider_instance_id,"fromModelSelection":old.model_selection,
         "strategy":"full_thread_summary"}
    ]))
    .unwrap();
    a.store().append(&id, events).unwrap();
    registry::update_bot(&a, &bot.bot_id, |p| {
        p.default_model_selection = target.clone()
    })
    .unwrap()
    .unwrap();
    let pending = a.store().fold(&id).unwrap().pending_handoff.unwrap();
    let live_export = export(&a, &roster()).await;
    a.shutdown().await;
    drop(a);
    let a = open(&src).await;
    let before = a.store().read_after(&id, 0).unwrap();
    assert_eq!(
        a.store().fold(&id).unwrap().pending_handoff.as_ref(),
        Some(&pending)
    );
    let bytes = export(&a, &roster()).await.unwrap();
    assert_eq!(live_export.unwrap(), bytes);
    assert_eq!(a.store().read_after(&id, 0).unwrap(), before);
    assert_eq!(a.store().fold(&id).unwrap().pending_handoff, Some(pending));
    assert_eq!(a.store().card(&id).unwrap().engine.model_selection, target);
    let wire = std::str::from_utf8(&bytes).unwrap();
    for local in [
        "provider.switched",
        "source-native-session",
        "source-only-handoff",
        "persistenceMode",
    ] {
        assert!(!wire.contains(local), "{local}");
    }
    let op = "idle-switch";
    let map = verify_replica(&b, op, &bytes).await.unwrap();
    assert_eq!(verify_candidate(&b, op, &bytes).await.unwrap(), map);
    assert_eq!(stage(&b, op, &bytes).await.unwrap(), map);
    assert!(b.bot(&BotId::new(&map["A/goat"])).is_none());
    activate(&b, op).await.unwrap();
    let moved = b.bot(&BotId::new(&map["A/goat"])).unwrap();
    let (card, fold) = b.store().card_and_fold(&moved.session_thread_id).unwrap();
    assert_eq!(card.engine.model_selection, target.without_persistence());
    assert_eq!(card.engine.provider_instance_id, target.instance_id);
    assert!(card.engine_ref.is_none() && fold.pending_handoff.is_none());
    assert!(fold.queued_inputs.is_empty() && fold.active_run_id.is_none());
    assert_eq!(fold.counters.runs, 1);
    assert!(b.store().read_after(&card.id, 0).unwrap().iter().any(|l| {
        matches!(&l.event, LogEvent::InputAccepted(i) if i.text == "earlier message")
    }));
    let mut forged: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let mut restored_options = forged.clone();
    restored_options["bots"]["A/goat"]["chats"][0]["model"] = json!(target);
    assert_eq!(
        verify_replica(&b, "persistence", &canonical(&restored_options).unwrap())
            .await
            .unwrap_err(),
        "nonportable Hub model selection"
    );
    let lines = forged["bots"]["A/goat"]["chats"][0]["lines"]
        .as_array_mut()
        .unwrap();
    let switch = before
        .iter()
        .find(|l| matches!(l.event, LogEvent::ProviderSwitched(_)))
        .unwrap();
    lines.push(json!(switch));
    assert_eq!(
        verify_replica(&b, "forged", &canonical(&forged).unwrap())
            .await
            .unwrap_err(),
        "invalid Hub conversation record"
    );

    // A handoff remains pending while admission and then a run are in flight.
    for (index, event) in [
        json!({"type":"input.accepted","inputId":"two","clientRequestId":"two","from":{"kind":"user"},
               "mode":"followup","startsRun":true,"text":"next","attachments":[]}),
        json!({"type":"run.started","runId":"r2","inputIds":["two"],"generation":2}),
    ].into_iter().enumerate() {
        a.store()
            .append(&id, vec![serde_json::from_value(event).unwrap()])
            .unwrap();
        let fold = a.store().fold(&id).unwrap();
        assert!(fold.pending_handoff.is_some());
        assert_eq!(fold.active_run_id.is_some(), index == 1);
        assert_eq!(fold.starting_input_ids.len(), 1 - index);
        assert_eq!(
            export(&a, &roster()).await.unwrap_err(),
            "Hub conversation still active"
        );
    }
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn auto_hub_orphan_slack_allows_absent_managed_table_but_rejects_bad_schema() {
    let (src, a) = desk().await;
    let (_dst, b) = desk().await;
    let (_, created) = channel_source(&a);
    let id = ThreadId::new("thr_slack_disconnected");
    a.store().create(&id, *created).unwrap();
    let folder = src.path().join("channels/slack");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("state.sqlite");
    drop(goat2_host_channels::slack::conversations::SlackConversationStore::open(&path).unwrap());
    let bytes = export(&a, &roster()).await.unwrap();
    assert_eq!(bytes, export(&a, &roster()).await.unwrap());
    assert!(!std::str::from_utf8(&bytes).unwrap().contains(id.as_str()));
    verify_replica(&b, "no-managed-table", &bytes)
        .await
        .unwrap();
    assert!(a.store().card(&id).is_some());
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE slack_managed_conversations(thread_id TEXT PRIMARY KEY)")
        .unwrap();
    assert_eq!(
        export(&a, &roster()).await.unwrap_err(),
        "cannot read managed channel mapping"
    );
    drop(goat2_host_channels::slack::outbox::SlackOutboxLedger::open(&path).unwrap());
    rusqlite::Connection::open(&path).unwrap().execute_batch(
        r#"DROP TABLE slack_managed_conversations;
        CREATE TABLE slack_managed_conversations(thread_id TEXT PRIMARY KEY,
            connection_id TEXT NOT NULL, notified_seq INTEGER NOT NULL, reply_address_json TEXT NOT NULL);
        INSERT INTO slack_managed_conversations VALUES
            ('thr_slack_disconnected', 'managed', 1, '{"channelId":"channel"}')"#
    ).unwrap();
    let managed = decode(&export(&a, &roster()).await.unwrap()).unwrap();
    assert_eq!(managed.bots["A/goat"].channels[&id].connection, "managed");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            r#"INSERT INTO slack_conversations VALUES
            ('other', 'key', 'thr_slack_disconnected', '{"channelId":"other"}', 1, 1)"#,
        )
        .unwrap();
    assert_eq!(
        export(&a, &roster()).await.unwrap_err(),
        "ambiguous channel mapping"
    );
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn auto_hub_orphan_imports_preserve_one_live_route_and_leave_dangling_refs_at_source() {
    let (src, a) = desk().await;
    let (_dst, b) = desk().await;
    let (main, mut created) = channel_source(&a);
    let id = ThreadId::new("thr_telegram_imported");
    created.parent = Some(goat2_contracts::ParentRef::escalation_only(
        main.session_thread_id.clone(),
        goat2_contracts::ItemId::new("channel"),
    ));
    a.store().create(&id, *created.clone()).unwrap();
    let binding = channels::Binding {
        machine: "original".into(),
        source_thread: ThreadId::new("thr_telegram_source"),
        connection: "account".into(),
        conversation: "one".into(),
        notified_seq: 4,
        slack_address: None,
        receipts: Vec::new(),
    };
    let folder = registry::bot_dir(src.path(), &main.bot_id);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("hub-channels.json");
    let routes = BTreeMap::from([
        (ThreadId::new("thr_missing"), binding.clone()),
        (id.clone(), binding.clone()),
    ]);
    let saved = canonical(&routes).unwrap();
    std::fs::write(&path, &saved).unwrap();
    let bytes = export(&a, &roster()).await.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    let manifest = decode(&bytes).unwrap();
    let m = &manifest.bots["A/goat"];
    assert_eq!(m.chats.len(), 2);
    assert_eq!(m.channels.len(), 1);
    assert!(m.channels[&id] == binding);
    let map = stage(&b, "import", &bytes).await.unwrap();
    activate(&b, "import").await.unwrap();
    let mapped = channels::references(&b, &BotId::new(&map["A/goat"])).unwrap();
    assert_eq!(mapped.len(), 1);
    assert!(mapped.values().next().unwrap() == &binding);
    let installed = mapped.first_key_value().unwrap().0.clone();
    b.board()
        .create_board(
            installed,
            goat2_contracts::BoardTrustPartition::Personal,
            goat2_host_ports::board::BoardEffectiveWakePolicy::Always,
        )
        .await
        .unwrap();
    assert!(boards::required(&b, &map).await.unwrap());
    verify_replica(&a, "return", &export(&b, &map).await.unwrap())
        .await
        .unwrap();
    let missing = src.path().join("threads/thr_missing");
    std::fs::create_dir(&missing).unwrap();
    assert_eq!(
        export(&a, &roster()).await.unwrap_err(),
        "cannot read imported channel"
    );
    std::fs::remove_dir(missing).unwrap();
    // An unreadable local database isn't evidence of a disconnected conversation.
    let telegram = src.path().join("channels/telegram");
    std::fs::create_dir_all(&telegram).unwrap();
    std::fs::write(telegram.join("state.sqlite"), b"broken database").unwrap();
    assert!(export(&a, &roster()).await.is_err());
    std::fs::remove_file(telegram.join("state.sqlite")).unwrap();
    // Two different live histories must never both post to the same route.
    a.store()
        .create(&ThreadId::new("thr_missing"), *created)
        .unwrap();
    assert_eq!(
        export(&a, &roster()).await.unwrap_err(),
        "duplicate channel binding"
    );
    a.shutdown().await;
    b.shutdown().await;
}
/// #6215: a gate-script, webhook or app event routine never travels in an archive. The computer that
/// installs its own archive (late-solo adoption) rebinds it to the installed chat instead.
#[tokio::test]
async fn local_only_routines_stay_home_and_follow_a_self_installed_archive() {
    use crate::scheduled_tasks::{CreateTaskRequest, StoredSchedule};
    let (_src, a) = desk().await;
    let (_dst, b) = desk().await;
    let thread = a.bot(&BotId::new("goat")).unwrap().session_thread_id;
    let tasks = a.scheduled_tasks();
    let plain = tasks
        .create_task(CreateTaskRequest {
            title: "Plain".into(),
            prompt: "Check in".into(),
            bound_thread_id: Some(thread.to_string()),
            project_id: "source-only".into(),
            ..Default::default()
        })
        .unwrap();
    let mut gate = tasks.get_task(&plain.scheduled_task_id).unwrap().unwrap();
    gate.id = "gate".into();
    gate.title = "Gate".into();
    gate.gate_script = Some("exit 1 # local-gate-canary".into());
    let mut hook = gate.clone();
    hook.id = "hook".into();
    hook.title = "Hook".into();
    hook.gate_script = None;
    hook.schedule = StoredSchedule::Webhook {
        signature: None,
        max_delivery_age_minutes: None,
        dedupe: None,
        filters: None,
        allow_checks_without_pull_request: None,
        capture_mode: None,
    };
    hook.next_run_at_ms = None;
    hook.webhook_token = Some("local-webhook-canary".into());
    let mut event = hook.clone();
    event.id = "event".into();
    event.title = "Event".into();
    event.webhook_token = None;
    event.prompt = "local-app-event-canary".into();
    event.schedule = StoredSchedule::AppEvent {
        provider: goat2_contracts::AppEventProvider::Slack,
        connection_id: "slack-local".into(),
        account_id: None,
        event_type: "message".into(),
        config: goat2_contracts::AppEventSourceConfig::default(),
        filters: None,
        coalesce_window_seconds: None,
        same_conversation: false,
    };
    {
        let mut store = tasks.store().lock().unwrap();
        store.insert_task(&gate).unwrap();
        store.insert_task(&hook).unwrap();
        store.insert_task(&event).unwrap();
    }
    let bytes = export(&a, &roster()).await.unwrap();
    let wire = std::str::from_utf8(&bytes).unwrap();
    assert!(!wire.contains("local-gate-canary") && !wire.contains("local-webhook-canary"));
    assert!(!wire.contains("local-app-event-canary"));

    // Another computer installs only the portable routine, and a local routine of its own
    // whose chat id happens to match a moved chat stays where it is.
    let mut foreign = gate.clone();
    foreign.id = "foreign".into();
    foreign.title = "Foreign".into();
    b.scheduled_tasks()
        .store()
        .lock()
        .unwrap()
        .insert_task(&foreign)
        .unwrap();
    stage(&b, "move", &bytes).await.unwrap();
    activate(&b, "move").await.unwrap();
    let titles: Vec<_> = b
        .scheduled_tasks()
        .list_tasks(None)
        .unwrap()
        .into_iter()
        .filter(|t| t.scheduled_task_id != "foreign")
        .map(|t| t.title)
        .collect();
    assert_eq!(titles, ["Plain"]);
    let foreign = b.scheduled_tasks().get_task("foreign").unwrap().unwrap();
    assert_eq!(foreign.bound_thread_id.as_deref(), Some(thread.as_str()));

    // Installing its own archive, this computer keeps its local-only routines running.
    let map = stage_own(&a, "self", &bytes).await.unwrap();
    activate(&a, "self").await.unwrap();
    let installed = a
        .bot(&BotId::new(&map["A/goat"]))
        .unwrap()
        .session_thread_id;
    assert_ne!(installed, thread);
    for id in ["gate", "hook", "event"] {
        let task = tasks.get_task(id).unwrap().unwrap();
        assert_eq!(task.bound_thread_id.as_deref(), Some(installed.as_str()));
        assert!(
            task.gate_script.is_some()
                || task.webhook_token.is_some()
                || task.schedule.is_app_event()
        );
    }
    let original = tasks.get_task(&plain.scheduled_task_id).unwrap().unwrap();
    assert_eq!(original.bound_thread_id.as_deref(), Some(thread.as_str()));
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn hub_archive_exports_and_restores_more_than_32_bot_chat_tabs() {
    use crate::api::WsHost;
    let (_src, a) = desk().await;
    let (_dst, b) = desk().await;
    let main_id = BotId::new("goat");
    let mut tab_ids = Vec::new();
    for i in 0..40 {
        let action = BotChatTabAction::Open {
            title: Some(if i == 15 {
                "GOAT".into()
            } else {
                format!("Chat {i}")
            }),
            model_selection: None,
        };
        let tab = bot_chat_tab(&a, &main_id, action).await.unwrap();
        tab_ids.push(tab.thread_id.unwrap());
    }
    for thread_id in tab_ids.into_iter().take(15) {
        let action = BotChatTabAction::Close { thread_id };
        bot_chat_tab(&a, &main_id, action).await.unwrap();
    }
    let bytes = export(&a, &roster()).await.unwrap();
    let map = stage(&b, "move-many-tabs", &bytes).await.unwrap();
    activate(&b, "move-many-tabs").await.unwrap();

    let restored = b.bot(&BotId::new(&map["A/goat"])).unwrap();
    assert_eq!(restored.chat_tabs.len(), 40);
    assert_eq!(restored.open_chats().len(), 26); // session + 25 open tabs
    let tabs = &restored.chat_tabs;
    assert_eq!(tabs.iter().filter(|t| t.closed_at.is_some()).count(), 15);
    assert_eq!(restored.last_closed_chat(), Some(&tabs[14].thread_id));
    let id = &tabs[15].thread_id;
    let send = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"r", "clientRequestId":"hello", "threadId":id, "mode":"followup", "text":"hi"
    })).unwrap();
    b.command(send).await.unwrap();
    assert_eq!(b.store().card(id).unwrap().title, "GOAT");
    a.shutdown().await;
    b.shutdown().await;
}

/// Tool calls do not travel, so without the carried mark the new Hub would take the chat for clean.
#[tokio::test]
async fn a_moved_chat_keeps_its_google_workspace_mark() {
    let (_src, a) = desk().await;
    let (_dst, b) = desk().await;
    let main = a.bot(&BotId::new("goat")).unwrap().session_thread_id;
    let clean = export(&a, &roster()).await.unwrap();
    let clean = String::from_utf8_lossy(&clean).into_owned();
    assert!(
        !clean.contains("\"workspace\""),
        "an older Hub still reads a clean move"
    );
    let gmail = std::collections::BTreeSet::from(["gmail".to_owned()]);
    a.note_workspace_data(&main, &gmail).unwrap();
    let bytes = export(&a, &roster()).await.unwrap();
    let mapped = stage(&b, "marked", &bytes).await.unwrap();
    activate(&b, "marked").await.unwrap();
    let moved = b.bot(&BotId::new(&mapped["A/goat"])).unwrap();
    assert_eq!(b.workspace_data_of(&moved.session_thread_id), Ok(gmail));
    a.shutdown().await;
    b.shutdown().await;
}
