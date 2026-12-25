use super::*;
use goat2_contracts::{
    PersistenceControlAction::{self, Pause, Resume},
    RunId, StoppedBy,
};
use goat2_host::engine::{EngineEvent, TurnOutcome};

async fn catalog(t: &T) {
    let mut probe = ready_probe("1");
    probe.models[0].slug = "test-model".into();
    probe.models[0].capabilities = Some(serde_json::from_value(serde_json::json!({
        "optionDescriptors":[
            {"type":"boolean","id":"persistenceMode","label":"Persistence"},
            {"type":"select","id":"reasoningEffort","label":"Effort","options":[{"id":"high","label":"High"}]}
        ]
    })).unwrap());
    t.fake.set_probe(Ok(probe));
    t.host
        .command(refresh("catalog", Some(selection().instance_id.as_str())))
        .await
        .unwrap();
    eventually_provider(t, |e| e.probe.models.iter().any(|m| m.slug == "test-model")).await;
}

async fn start(t: &T) -> (ThreadId, RunId) {
    catalog(t).await;
    let id = start_user_thread(t, "thread", None).await;
    enable(t, &id).await;
    send(t, &id, "start", "Original task", InputMode::Followup).await;
    eventually("initial turn", || running(t, &id)).await;
    let run = t.host.store().card(&id).unwrap().active_run_id.unwrap();
    (id, run)
}

async fn enable(t: &T, id: &ThreadId) {
    let selected = serde_json::from_value(serde_json::json!({
        "instanceId":selection().instance_id,"model":selection().model,
        "options":[{"id":"reasoningEffort","value":"high"},{"id":"persistenceMode","value":true}]
    }))
    .unwrap();
    t.host
        .command(ClientFrame::ChangeThread {
            machine: None,
            req_id: "select".into(),
            client_request_id: "select".into(),
            thread_id: id.clone(),
            model_selection: Some(selected),
            runtime_mode: None,
            interaction_mode: None,
            follow_up_mode: None,
        })
        .await
        .unwrap();
}

fn control(id: &ThreadId, run: &RunId, action: PersistenceControlAction, key: &str) -> ClientFrame {
    ClientFrame::PersistenceControl {
        machine: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        expected_run_id: run.clone(),
        action,
    }
}

fn paused(t: &T, id: &ThreadId) -> Option<RunId> {
    t.host.store().card(id).unwrap().persistence_paused_run_id
}

async fn pause(t: &T, id: &ThreadId, run: &RunId) {
    t.host
        .command(control(id, run, Pause, "pause"))
        .await
        .unwrap();
    eventually("engine confirmed pause", || {
        paused(t, id).as_ref() == Some(run)
    })
    .await;
    assert!(events(t,id).iter().any(|e| matches!(e, LogEvent::RunFinished(f)
        if &f.run_id == run && f.outcome == RunOutcome::Interrupted && f.stopped_by == Some(StoppedBy::PersistencePause))));
}

#[tokio::test]
async fn resumes_once_on_the_original_session_after_reconnect() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_at(dir.path(), None, FakeEngine::new(manual()), 1).await;
    let (id, run) = start(&t).await;
    let original = t.host.store().card(&id).unwrap().engine_ref.unwrap();
    pause(&t, &id, &run).await;
    t.host.shutdown().await;
    drop(t);
    let t = open_at(dir.path(), None, FakeEngine::new(manual()), 2).await;
    catalog(&t).await;
    assert_eq!(paused(&t, &id), Some(run.clone()));
    assert!(
        t.host
            .command(control(&id, &"stale".into(), Resume, "old"))
            .await
            .is_err()
    );
    let frame = control(&id, &run, Resume, "resume");
    let ack = t.host.command(frame.clone()).await.unwrap();
    assert_eq!(t.host.command(frame).await.unwrap().input_id, ack.input_id);
    assert!(
        t.host
            .command(control(&id, &run, Resume, "again"))
            .await
            .is_err()
    );
    eventually("resumed turn", || running(&t, &id)).await;
    assert_eq!(paused(&t, &id), None);
    assert_eq!(turns(&t, &id).len(), 1);
    assert!(t.fake.calls().iter().any(|c| matches!(c, FakeCall::Start {thread_id, resume: Some(r), ..} if thread_id == &id && r == &original.id)));
    let accepted: Vec<_> = events(&t, &id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::InputAccepted(a) => Some(a),
            _ => None,
        })
        .collect();
    assert_eq!(accepted.len(), 2);
    assert_eq!(Some(&accepted[1].input_id), ack.input_id.as_ref());
    assert_eq!(accepted[1].text, "Continue the paused task.");
    assert!(accepted[1].attachments.is_empty() && accepted[1].context_records.is_empty());
    assert!(!t.fake.turn_texts(&id).join("").contains("Original task"));
}

#[tokio::test]
async fn a_pause_holds_existing_work_and_resume_cannot_jump_the_queue() {
    let t = setup(manual()).await;
    let (id, run) = start(&t).await;
    send(&t, &id, "next", "next task", InputMode::Followup).await;
    pause(&t, &id, &run).await;
    assert!(t.host.is_queue_held(&id));
    assert!(
        t.host
            .command(control(&id, &run, Resume, "resume"))
            .await
            .is_err()
    );
    assert_eq!(turns(&t, &id).len(), 1);
    assert_eq!(t.host.store().fold(&id).unwrap().queued_inputs.len(), 1);
    assert_eq!(count(&t, &id, "input.accepted"), 2);
}

#[tokio::test]
async fn pause_needs_the_observed_persistent_run_and_no_active_goal() {
    let t = setup(manual()).await;
    let (id, run) = start(&t).await;
    assert!(
        t.host
            .command(control(&id, &"stale".into(), Pause, "stale"))
            .await
            .is_err()
    );
    let goal =
        serde_json::from_value(serde_json::json!({"objective":"test","status":"active"})).unwrap();
    assert!(
        t.fake
            .emit(&id, EngineEvent::GoalUpdated { goal: Some(goal) })
    );
    eventually("goal active", || {
        t.host.store().card(&id).unwrap().goal.is_some()
    })
    .await;
    assert!(
        t.host
            .command(control(&id, &run, Pause, "goal"))
            .await
            .is_err()
    );
    assert!(running(&t, &id));
    assert!(!t.host.is_queue_held(&id));
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::GoalControl { .. } | FakeCall::Interrupt { .. }))
    );
    let plain = start_user_thread(&t, "plain", Some("simple")).await;
    eventually("plain turn", || running(&t, &plain)).await;
    let other = t.host.store().card(&plain).unwrap().active_run_id.unwrap();
    assert!(
        t.host
            .command(control(&plain, &other, Pause, "ordinary"))
            .await
            .is_err()
    );
    assert!(running(&t, &plain));
}

#[tokio::test]
async fn only_the_matching_real_interruption_can_confirm_pause() {
    for outcome in ["completed", "failed", "exit", "forced", "timeout"] {
        let t = setup(manual()).await;
        let (id, run) = start(&t).await;
        t.fake.hold_interrupts(true);
        t.host
            .command(control(&id, &run, Pause, "request"))
            .await
            .unwrap();
        assert_eq!(paused(&t, &id), None);
        assert!(
            t.host
                .command(control(&id, &run, Pause, "duplicate"))
                .await
                .is_err()
        );
        assert!(
            t.host
                .command(control(&id, &run, Resume, "early"))
                .await
                .is_err()
        );
        let turn_id = t.fake.active_turn(&id).unwrap();
        match outcome {
            "completed" => assert!(t.fake.finish_turn(&id, "done")),
            "failed" => assert!(t.fake.emit(
                &id,
                EngineEvent::TurnFinished {
                    turn_id,
                    outcome: TurnOutcome::Failed {
                        reason: "failed".into()
                    }
                }
            )),
            "exit" => assert!(t.fake.crash(&id, "disconnected")),
            "timeout" => {
                t.host.runtime_update(&id, |rt| {
                    let stop = rt.run_stop.as_mut().unwrap();
                    stop.unresponsive_at = Some(stop.requested_at.clone());
                });
                assert_eq!(t.fake.release_interrupts(&id), 1);
            }
            _ => {
                let (reply, rx) = tokio::sync::oneshot::channel();
                assert!(t.host.send(
                    &id,
                    goat2_host::core::actor::Msg::ForceStop(
                        "timeout".into(),
                        Some(run.clone()),
                        reply
                    )
                ));
                assert!(rx.await.unwrap());
            }
        }
        eventually("finished", || count(&t, &id, "run.finished") == 1).await;
        assert_eq!(paused(&t, &id), None, "{outcome}");
        assert!(events(&t,&id).iter().any(|e| matches!(e,LogEvent::RunFinished(f)
            if f.stopped_by.is_none() && (outcome!="completed" || f.outcome==RunOutcome::Completed))));
        assert!(
            t.host
                .command(control(&id, &run, Resume, "stale"))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn a_rejected_engine_pause_keeps_the_turn_live_and_stop_ordinary() {
    let t = setup(manual()).await;
    catalog(&t).await;
    let id = start_user_thread(&t, "thread", None).await;
    enable(&t, &id).await;
    t.fake.hold_turn_started(&id, true);
    send(&t, &id, "start", "Original task", InputMode::Followup).await;
    eventually("recorded before start event", || running(&t, &id)).await;
    let run = t.host.store().card(&id).unwrap().active_run_id.unwrap();
    // An unrelated engine finish cannot acknowledge this run.
    let pgen = t.host.runtime_of(&id).unwrap().process_generation;
    assert!(t.host.send(
        &id,
        goat2_host::core::actor::Msg::Engine {
            pgen,
            event: EngineEvent::TurnFinished {
                turn_id: "other".into(),
                outcome: TurnOutcome::Interrupted
            }
        }
    ));
    let denied = t
        .host
        .command(control(&id, &run, Pause, "rejected"))
        .await
        .unwrap_err();
    assert!(denied.message.contains("could not pause"));
    assert!(running(&t, &id));
    assert!(!t.host.is_queue_held(&id));
    assert!(t.host.runtime_of(&id).unwrap().run_stop.is_none());
    assert_eq!(count(&t, &id, "run.finished"), 0);
    t.fake.hold_turn_started(&id, false);
    t.host.stop_thread(&id, true).await.unwrap();
    eventually("ordinary stop", || count(&t, &id, "run.finished") == 1).await;
    assert_eq!(paused(&t, &id), None);
    assert!(
        events(&t, &id)
            .iter()
            .any(|e| matches!(e,LogEvent::RunFinished(f) if f.stopped_by==Some(StoppedBy::Person)))
    );
}

#[tokio::test]
async fn clearing_the_paused_session_refuses_resume_without_new_engine_or_input() {
    let t = setup(manual()).await;
    let (id, run) = start(&t).await;
    pause(&t, &id, &run).await;
    let (reply, rx) = tokio::sync::oneshot::channel();
    assert!(t.host.send(
        &id,
        goat2_host::core::actor::Msg::ClearSession {
            reason: Default::default(),
            reply
        }
    ));
    rx.await.unwrap().unwrap();
    assert_eq!(paused(&t, &id), None);
    assert!(
        t.host
            .command(control(&id, &run, Resume, "cleared"))
            .await
            .is_err()
    );
    assert_eq!(count(&t, &id, "input.accepted"), 1);
    assert_eq!(
        t.fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Start { thread_id, .. } if thread_id==&id))
            .count(),
        1
    );
}

#[tokio::test]
async fn a_replacement_session_never_receives_the_continuation() {
    let t = setup(manual()).await;
    let (id, run) = start(&t).await;
    pause(&t, &id, &run).await;
    t.host.stop_idle_session_for_workspace(&id).await.unwrap();
    t.fake.set_driver(goat2_contracts::EngineDriver::Pi);
    t.host
        .command(control(&id, &run, Resume, "mismatch"))
        .await
        .unwrap();
    eventually("rejected replacement", || {
        count(&t, &id, "run.finished") == 2
    })
    .await;
    assert_eq!(turns(&t, &id).len(), 1);
    assert!(events(&t,&id).iter().any(|e| matches!(e, LogEvent::RunFinished(f)
        if f.outcome==RunOutcome::Failed && f.reason.as_deref()==Some("The paused session could not be restored."))));
}

#[tokio::test]
async fn an_active_goal_and_catalog_loss_refuse_resume_without_consuming_pause() {
    let t = setup(manual()).await;
    let (id, run) = start(&t).await;
    pause(&t, &id, &run).await;
    let goal =
        serde_json::from_value(serde_json::json!({"objective":"test","status":"active"})).unwrap();
    assert!(
        t.fake
            .emit(&id, EngineEvent::GoalUpdated { goal: Some(goal) })
    );
    eventually("goal active", || {
        t.host.store().card(&id).unwrap().goal.is_some()
    })
    .await;
    assert!(
        t.host
            .command(control(&id, &run, Resume, "goal"))
            .await
            .is_err()
    );
    assert!(t.fake.emit(&id, EngineEvent::GoalUpdated { goal: None }));
    eventually("goal cleared", || {
        t.host.store().card(&id).unwrap().goal.is_none()
    })
    .await;
    t.fake.set_probe(Ok(ready_probe("2")));
    t.host
        .command(refresh("lost", Some(selection().instance_id.as_str())))
        .await
        .unwrap();
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("2")).await;
    assert!(
        t.host
            .command(control(&id, &run, Resume, "unsupported"))
            .await
            .is_err()
    );
    assert_eq!(paused(&t, &id), Some(run));
    assert_eq!(count(&t, &id, "input.accepted"), 1);
    assert!(t.host.runtime_of(&id).unwrap().fenced.is_none());
}

#[tokio::test]
async fn checked_admission_rejects_past_heads_without_fencing_or_consuming_the_pause() {
    use goat2_host_ports::core::persistence::ResumeGuard;
    let t = setup(manual()).await;
    let (id, run) = start(&t).await;
    pause(&t, &id, &run).await;
    let card = t.host.store().card(&id).unwrap();
    let boundary = goat2_contracts::ThreadCursor {
        epoch: card.epoch.clone(),
        seq: card.applied_seq,
    };
    let guard = ResumeGuard::new(&card, run.clone()).unwrap();
    assert!(guard.admits(&card, &boundary));
    let mut changed = card.clone();
    changed
        .engine_ref
        .as_mut()
        .unwrap()
        .id
        .push_str("-replacement");
    assert!(!guard.admits(&changed, &boundary));
    t.host
        .store()
        .append(
            &id,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    title: Some("changed".into()),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    let mut checked = false;
    let decision = t
        .host
        .store()
        .append_recovery_decided(&id, &boundary, &mut |current| {
            checked = true;
            assert!(!guard.admits(current, &boundary));
            Vec::new()
        })
        .unwrap();
    assert!(checked && decision.is_none());
    assert_eq!(paused(&t, &id), Some(run.clone()));
    t.host
        .command(control(&id, &run, Resume, "fresh"))
        .await
        .unwrap();
    eventually("valid request still works", || turns(&t, &id).len() == 2).await;
    assert_eq!(count(&t, &id, "input.accepted"), 2);
}

#[tokio::test]
async fn a_paused_child_can_register_its_next_round_on_resume() {
    let t = setup(manual()).await;
    let (parent, _) = start(&t).await;
    let template = t.host.store().card(&parent).unwrap();
    let id = ThreadId::new("child");
    t.host
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::Worker,
                title: "Child".into(),
                project_id: template.project_id,
                bot_id: None,
                engine: template.engine,
                parent: Some(goat2_contracts::ParentRef {
                    thread_id: parent.clone(),
                    by_item_id: "task".into(),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                follow_up_mode: goat2_contracts::FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    send(&t, &id, "child-start", "first round", InputMode::Followup).await;
    eventually("child running", || running(&t, &id)).await;
    let run = t.host.store().card(&id).unwrap().active_run_id.unwrap();
    pause(&t, &id, &run).await;
    let registered = || {
        t.host
            .store()
            .fold(&parent)
            .unwrap()
            .running_child_ids
            .contains(&id)
    };
    eventually("parent informed", || !registered()).await;
    t.host
        .command(control(&id, &run, Resume, "resume"))
        .await
        .unwrap();
    eventually("registered new child turn", || {
        registered() && turns(&t, &id).len() == 2
    })
    .await;
    assert_eq!(count(&t, &id, "input.accepted"), 2);
}

#[tokio::test]
async fn changing_the_card_cannot_retroactively_enable_or_disable_the_running_turn() {
    let t = setup(manual()).await;
    let (id, run) = start(&t).await;
    let saved = t.host.store().card(&id).unwrap().engine.model_selection;
    let change = |id: &ThreadId, selection: ModelSelection| {
        t.host
            .store()
            .append(
                id,
                vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection: Some(selection),
                        ..Default::default()
                    },
                ))],
            )
            .unwrap();
    };
    change(&id, selection());
    assert!(
        t.host
            .command(control(&id, &run, Pause, "disabled"))
            .await
            .is_err()
    );
    assert!(running(&t, &id));
    let plain = start_user_thread(&t, "plain", Some("plain")).await;
    eventually("ordinary run", || running(&t, &plain)).await;
    let ordinary = t.host.store().card(&plain).unwrap().active_run_id.unwrap();
    change(&plain, saved);
    let denied = t
        .host
        .command(control(&plain, &ordinary, Pause, "late"))
        .await
        .unwrap_err();
    assert!(denied.message.contains("changed"));
    assert!(running(&t, &plain));
    assert!(!t.host.is_queue_held(&plain));
}

#[tokio::test]
async fn a_person_stop_supersedes_pending_pause_without_a_second_interrupt() {
    let t = setup(manual()).await;
    let (id, run) = start(&t).await;
    t.fake.hold_interrupts(true);
    t.host
        .command(control(&id, &run, Pause, "pause"))
        .await
        .unwrap();
    let pgen = t.host.runtime_of(&id).unwrap().process_generation;
    assert!(t.host.send(
        &id,
        goat2_host::core::actor::Msg::Engine {
            pgen,
            event: EngineEvent::TurnFinished {
                turn_id: "unrelated".into(),
                outcome: TurnOutcome::Interrupted
            }
        }
    ));
    assert_eq!(t.host.stop_thread(&id, true).await.unwrap(), Some(run));
    assert_eq!(t.fake.release_interrupts(&id), 1);
    eventually("stopped", || count(&t, &id, "run.finished") == 1).await;
    assert_eq!(paused(&t, &id), None);
    assert!(
        events(&t, &id)
            .iter()
            .any(|e| matches!(e,LogEvent::RunFinished(f) if f.stopped_by==Some(StoppedBy::Person)))
    );
}

#[tokio::test]
async fn a_model_change_while_interrupting_cannot_transfer_the_pause() {
    let t = setup(manual()).await;
    let (id, run) = start(&t).await;
    t.fake.hold_interrupts(true);
    t.host
        .command(control(&id, &run, Pause, "pause"))
        .await
        .unwrap();
    let mut other = t.host.store().card(&id).unwrap().engine.model_selection;
    other.model = "different".into();
    t.host
        .store()
        .append(
            &id,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    model_selection: Some(other),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    assert_eq!(t.fake.release_interrupts(&id), 1);
    eventually("interrupted", || count(&t, &id, "run.finished") == 1).await;
    assert_eq!(paused(&t, &id), None);
    assert!(
        events(&t, &id)
            .iter()
            .any(|e| matches!(e,LogEvent::RunFinished(f)
        if f.outcome == RunOutcome::Interrupted && f.stopped_by.is_none()))
    );
}

#[tokio::test]
async fn transport_retry_cannot_replay_a_continuation_as_plain_input() {
    let t = setup(manual()).await;
    let (id, run) = start(&t).await;
    pause(&t, &id, &run).await;
    t.host
        .command(control(&id, &run, Resume, "resume"))
        .await
        .unwrap();
    eventually("continuation", || running(&t, &id)).await;
    let resumed = t.host.store().card(&id).unwrap().active_run_id.unwrap();
    assert!(t.fake.finish_turn(&id, "settled"));
    eventually("settled", || count(&t, &id, "run.finished") == 2).await;
    t.host.runtime_update(&id, |rt| {
        rt.provider_wait = Some(goat2_contracts::ProviderWait {
            run_id: resumed.clone(),
            state: goat2_contracts::ProviderWaitState::Exhausted,
            failure: None,
            retry: None,
            since: goat2_contracts::IsoDateTime("2026-12-01T00:00:00Z".into()),
            next_retry_at: None,
            gives_up_at: None,
        });
    });
    let refusal = t
        .host
        .command(ClientFrame::RetryThread {
            req_id: "retry".into(),
            client_request_id: "retry".into(),
            thread_id: id.clone(),
            expected_run_id: Some(resumed),
            machine: None,
            skip_setup: None,
        })
        .await
        .unwrap_err();
    assert_eq!(refusal.reason, "not_allowed");
    assert_eq!(count(&t, &id, "input.accepted"), 2);
}
