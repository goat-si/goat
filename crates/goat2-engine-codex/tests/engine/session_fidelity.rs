//! Session durability, live settings, approval fidelity and Codex's review and operational notices.

use super::*;
use goat2_contracts::{AutoReviewDecision, NoticeSeverity};
#[cfg(unix)]
use goat2_engine_api::ProgramStatus;

fn selection_with(model: &str, effort: Option<&str>) -> ModelSelection {
    let options = effort.map(|e| json!([{"id": "reasoningEffort", "value": e}]));
    serde_json::from_value(json!({"instanceId": "codex", "model": model, "options": options}))
        .unwrap()
}

fn settings_with(model: &str, effort: Option<&str>, mode: RuntimeMode) -> TurnSettings {
    TurnSettings {
        run_id: Some(goat2_contracts::RunId::new("run-1")),
        ..TurnSettings::new(selection_with(model, effort), mode)
    }
}

/// A thread with "turn-60" running.
fn running_turn() -> (Vec<Entry>, String) {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let template = basic_turn_start_template(&thread);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(later_turn(&template, 60, &thread, "turn-60"));
    (entries, thread)
}

async fn start_running(name: &str, entries: Vec<Entry>, mode: RuntimeMode) -> EngineHandle {
    let mut h = start(&synthetic(name, entries), mode.clone(), None, |_| {}).await;
    let turn = accepted(
        h.session
            .start_turn(input("goat-input-1", "hi"), &settings(mode))
            .await,
    );
    assert_eq!(turn, "turn-60");
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    h
}

fn settings_update(rpc: u64, thread: &str, params: Value) -> Entry {
    let mut all = json!({"threadId": thread, "turnId": "turn-60"});
    all.as_object_mut()
        .unwrap()
        .extend(params.as_object().unwrap().clone());
    expect(json!({"id": rpc, "method": "turn/settings/update", "params": all}))
}

fn command_request(id: u64, thread: &str, turn: &str, item: &str) -> Entry {
    emit(
        json!({"id": id, "method": "item/commandExecution/requestApproval", "params": {
            "threadId": thread, "turnId": turn, "itemId": item, "startedAtMs": 1, "command": "ls"}}),
    )
}

fn answer(outcome: RequestOutcome) -> RequestAnswer {
    RequestAnswer {
        outcome,
        text: None,
        answers: None,
    }
}

fn notices(events: &[EngineEvent]) -> Vec<(String, Option<NoticeSeverity>)> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::SystemNotice { message, severity } => {
                    Some((message.clone(), severity.clone()))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

// ---- live settings ----

#[tokio::test]
async fn a_settings_change_codex_applies_to_the_turn_lets_the_next_steer_in() {
    let (mut entries, thread) = running_turn();
    entries.push(settings_update(
        70,
        &thread,
        json!({"model": "gpt-6.1-terra", "effort": "high", "serviceTier": null, "approvalsReviewer": "user"}),
    ));
    entries.push(emit(json!({"id": 70, "result": {"status": "applied"}})));
    entries.push(adopting_steer(71, &thread, "turn-60", "goat-input-2"));
    entries.push(steer_taken(71, "turn-60"));
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    let mode = RuntimeMode::ApprovalRequired;
    let mut h = start_running("live-settings-applied", entries, mode.clone()).await;
    h.session
        .set_config(&settings_with("gpt-6.1-terra", Some("high"), mode))
        .await
        .unwrap();
    assert_eq!(
        h.session
            .steer("turn-60", input("goat-input-2", "hi"))
            .await,
        SteerResult::Accepted
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn a_settings_change_codex_does_not_apply_queues_the_next_steer() {
    for (name, reply) in [
        (
            "unsupported",
            json!({"id": 70, "error": {"code": -32601, "message": "method not found"}}),
        ),
        // As codex 0.180.0 answers a feature that is off, and a method it does not know.
        (
            "off",
            json!({"id": 70, "error": {"code": -32600,
                "message": "turn settings updates require the step_model_switching feature"}}),
        ),
        (
            "unknown",
            json!({"id": 70, "error": {"code": -32600,
                "message": "Invalid request: unknown variant `turn/settings/update`"}}),
        ),
        (
            "refused",
            json!({"id": 70, "error": {"code": -32600, "message": "unknown model"}}),
        ),
        (
            "gone",
            json!({"id": 70, "result": {"status": "targetUnavailable"}}),
        ),
    ] {
        let (mut entries, thread) = running_turn();
        entries.push(settings_update(
            70,
            &thread,
            json!({"model": "gpt-6.1-terra", "effort": "high", "serviceTier": null, "approvalsReviewer": "user"}),
        ));
        entries.push(emit(reply));
        let mode = RuntimeMode::ApprovalRequired;
        let h = start_running(&format!("live-settings-{name}"), entries, mode.clone()).await;
        h.session
            .set_config(&settings_with("gpt-6.1-terra", Some("high"), mode))
            .await
            .unwrap();
        let steer = h
            .session
            .steer("turn-60", input("goat-input-2", "hi"))
            .await;
        assert!(
            matches!(&steer, SteerResult::Declined { reason } if reason.contains("differ")),
            "{name}: {steer:?}"
        );
        if ["unsupported", "off", "unknown"].contains(&name) {
            // Not asked again: the fake ends the process on a frame it does not expect.
            let mode = RuntimeMode::ApprovalRequired;
            h.session
                .set_config(&settings_with("gpt-6-sol", Some("low"), mode))
                .await
                .unwrap();
        }
        finish(h).await;
    }
}

/// Codex may have applied a change it did not answer in time: going back to the settings from
/// before is sent too, and no steer goes in until Codex confirmed some.
#[tokio::test]
async fn an_unanswered_settings_change_leaves_the_turns_settings_unknown() {
    let (mut entries, thread) = running_turn();
    for (rpc, effort, status) in [
        (70, "low", Some("applied")),
        (71, "high", None),
        (72, "low", Some("targetUnavailable")),
        (73, "low", Some("applied")),
    ] {
        entries.push(settings_update(
            rpc,
            &thread,
            json!({"model": "gpt-6-sol", "effort": effort, "serviceTier": null, "approvalsReviewer": "user"}),
        ));
        if let Some(status) = status {
            entries.push(emit(json!({"id": rpc, "result": {"status": status}})));
        }
    }
    entries.push(adopting_steer(74, &thread, "turn-60", "goat-input-3"));
    entries.push(steer_taken(74, "turn-60"));
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    let mode = RuntimeMode::ApprovalRequired;
    let mut h = start_running("live-settings-unanswered", entries, mode.clone()).await;
    h.session
        .set_config(&settings_with("gpt-6-sol", Some("low"), mode.clone()))
        .await
        .unwrap();
    for effort in ["high", "low"] {
        h.session
            .set_config(&settings_with("gpt-6-sol", Some(effort), mode.clone()))
            .await
            .unwrap();
        let steer = h
            .session
            .steer("turn-60", input("goat-input-2", "hi"))
            .await;
        assert!(matches!(steer, SteerResult::Declined { .. }), "{steer:?}");
    }
    h.session
        .set_config(&settings_with("gpt-6-sol", Some("low"), mode))
        .await
        .unwrap();
    let steer = h
        .session
        .steer("turn-60", input("goat-input-3", "hi"))
        .await;
    assert_eq!(steer, SteerResult::Accepted);
    until(&mut h, is_finished).await;
    finish(h).await;
}

/// Two changes are on their way and the last one names the settings from before: the turn can run
/// with either until Codex answered both.
#[tokio::test]
async fn a_steer_waits_while_a_settings_change_is_unanswered() {
    let (mut entries, thread) = running_turn();
    for (rpc, effort) in [(70, "low"), (71, "high"), (72, "low")] {
        entries.push(settings_update(
            rpc,
            &thread,
            json!({"model": "gpt-6-sol", "effort": effort, "serviceTier": null, "approvalsReviewer": "user"}),
        ));
        if rpc == 70 {
            entries.push(emit(json!({"id": 70, "result": {"status": "applied"}})));
        }
    }
    let mode = RuntimeMode::ApprovalRequired;
    let h = start_running("live-settings-in-flight", entries, mode.clone()).await;
    let with = |effort| settings_with("gpt-6-sol", Some(effort), mode.clone());
    h.session.set_config(&with("low")).await.unwrap();
    let (high, low) = (with("high"), with("low"));
    let (there, back, steer) = tokio::join!(
        h.session.set_config(&high),
        h.session.set_config(&low),
        h.session.steer("turn-60", input("goat-input-2", "hi")),
    );
    there.unwrap();
    back.unwrap();
    assert!(matches!(steer, SteerResult::Declined { .. }), "{steer:?}");
    finish(h).await;
}

/// turn/settings/update cannot clear an effort (null leaves it as it is), so a switch to the
/// model's default effort is not sent as if it could.
#[tokio::test]
async fn a_change_to_the_default_effort_is_not_claimed_as_applied() {
    let (entries, _) = running_turn();
    let mode = RuntimeMode::ApprovalRequired;
    let h = start_running("live-settings-default-effort", entries, mode.clone()).await;
    h.session
        .set_config(&settings_with(MODEL, None, mode))
        .await
        .unwrap();
    let steer = h
        .session
        .steer("turn-60", input("goat-input-2", "hi"))
        .await;
    assert!(matches!(steer, SteerResult::Declined { .. }), "{steer:?}");
    // The fake ends the process on a frame it does not expect: none was sent.
    finish(h).await;
}

#[tokio::test]
async fn a_mode_change_takes_effect_in_the_running_turn_and_ends_session_allowances() {
    let (mut entries, thread) = running_turn();
    entries.push(command_request(9, &thread, "turn-60", "c-9"));
    entries.push(expect(
        json!({"id": 9, "result": {"decision": "acceptForSession"}}),
    ));
    entries.push(adopting_steer(71, &thread, "turn-60", "goat-input-2"));
    entries.push(steer_taken(71, "turn-60"));
    // Full access now: answered without a card, and not by the old session allowance.
    entries.push(command_request(10, &thread, "turn-60", "c-10"));
    entries.push(expect(json!({"id": 10, "result": {"decision": "accept"}})));
    entries.push(marker(3));
    entries.push(adopting_steer(72, &thread, "turn-60", "goat-input-3"));
    entries.push(steer_taken(72, "turn-60"));
    entries.push(command_request(11, &thread, "turn-60", "c-11"));
    entries.push(expect(json!({"id": 11, "result": {"decision": "decline"}})));
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    let mode = RuntimeMode::ApprovalRequired;
    let mut h = start_running("live-mode", entries, mode.clone()).await;
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened { key, .. }) = opened.last() else {
        unreachable!()
    };
    h.session
        .answer_request(key, answer(RequestOutcome::AcceptForSession))
        .await
        .unwrap();
    h.session
        .set_config(&settings(RuntimeMode::FullAccess))
        .await
        .unwrap();
    assert_eq!(
        h.session
            .steer("turn-60", input("goat-input-2", "hi"))
            .await,
        SteerResult::Accepted
    );
    // Sent once the fake has the answer to request 10.
    until_marker(&mut h).await;
    let third = h.session.steer("turn-60", input("goat-input-3", "hi"));
    let back = async {
        h.session.set_config(&settings(mode)).await.unwrap();
    };
    let (third, ()) = tokio::join!(third, back);
    assert_eq!(third, SteerResult::Accepted);
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened { key, .. }) = opened.last() else {
        unreachable!()
    };
    assert!(key.ends_with(":11"), "{key}");
    h.session
        .answer_request(key, answer(RequestOutcome::Decline))
        .await
        .unwrap();
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn an_idle_settings_change_reaches_the_thread_and_a_refusal_is_harmless() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 70, "method": "thread/settings/update", "params": {
            "threadId": thread, "model": "gpt-6.1-terra", "effort": "high", "serviceTier": null,
            "approvalPolicy": "on-request", "approvalsReviewer": "auto_review",
            "sandboxPolicy": {"type": "workspaceWrite"}}}),
    ));
    entries.push(emit(
        json!({"id": 70, "error": {"code": -32601, "message": "method not found"}}),
    ));
    entries.push(marker(3));
    let mut h = start(
        &synthetic("idle-settings", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    h.session
        .set_config(&settings_with(
            "gpt-6.1-terra",
            Some("high"),
            RuntimeMode::Auto,
        ))
        .await
        .unwrap();
    until_marker(&mut h).await;
    // Codex does not know the method: it is not asked again.
    h.session
        .set_config(&settings(RuntimeMode::FullAccess))
        .await
        .unwrap();
    finish(h).await;
}

/// Back to the settings of the last turn: Codex has the ones in between by then.
#[tokio::test]
async fn an_idle_change_taken_back_reaches_the_thread_too() {
    let (mut entries, thread) = running_turn();
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    let update = |rpc: u64, policy: &str, sandbox: Value| {
        expect(
            json!({"id": rpc, "method": "thread/settings/update", "params": {
                "threadId": thread, "model": MODEL, "effort": "low", "serviceTier": null,
                "approvalPolicy": policy, "approvalsReviewer": "user", "sandboxPolicy": sandbox}}),
        )
    };
    entries.push(update(70, "on-request", json!({"type": "workspaceWrite"})));
    entries.push(emit(json!({"id": 70, "result": {}})));
    entries.push(update(71, "untrusted", json!({"type": "readOnly"})));
    entries.push(emit(json!({"id": 71, "result": {}})));
    entries.push(settings_update_model(72, &thread, "gpt-6-sol"));
    entries.push(emit(json!({"id": 72, "result": {}})));
    entries.push(settings_update_model(73, &thread, MODEL));
    entries.push(emit(json!({"id": 73, "result": {}})));
    entries.push(marker(3));
    let mode = RuntimeMode::ApprovalRequired;
    let mut h = start_running("idle-back", entries, mode.clone()).await;
    until(&mut h, is_finished).await;
    for settings in [
        settings(RuntimeMode::AutoAcceptEdits),
        settings(mode.clone()),
        settings_with("gpt-6-sol", Some("low"), mode.clone()),
        settings(mode),
    ] {
        h.session.set_config(&settings).await.unwrap();
    }
    until_marker(&mut h).await;
    finish(h).await;
}

fn settings_update_model(rpc: u64, thread: &str, model: &str) -> Entry {
    expect(
        json!({"id": rpc, "method": "thread/settings/update", "params": {
            "threadId": thread, "model": model, "effort": "low", "serviceTier": null,
            "approvalPolicy": "untrusted", "approvalsReviewer": "user",
            "sandboxPolicy": {"type": "readOnly"}}}),
    )
}

/// A goal resumed directly runs with the settings of the last turn: changed ones do not get into it
/// with a steer.
#[tokio::test]
async fn a_steer_into_a_resumed_goal_turn_waits_for_changed_settings() {
    let (mut entries, thread) = running_turn();
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    entries.push(expect(
        json!({"id": 80, "method": "thread/goal/set", "params": {
            "threadId": thread, "origin": "user", "status": "active"}}),
    ));
    entries.push(emit(json!({"id": 80, "result": {"goal": {
        "threadId": thread, "objective": "keep going", "status": "active", "tokenBudget": null,
        "tokensUsed": 1, "timeUsedSeconds": 1, "createdAt": 1, "updatedAt": 2}}})));
    entries.push(goal_updated(&thread, "active"));
    entries.push(emit(
        json!({"method": "turn/started", "params": {"threadId": thread, "turn": {
            "id": "goal-turn", "items": [], "status": "inProgress", "error": null}}}),
    ));
    entries.push(expect(
        json!({"id": 81, "method": "turn/settings/update", "params": {
            "threadId": thread, "turnId": "goal-turn", "model": "gpt-6-sol", "effort": "low",
            "serviceTier": null, "approvalsReviewer": "user"}}),
    ));
    entries.push(emit(
        json!({"id": 81, "error": {"code": -32600, "message": "unknown model"}}),
    ));
    let mode = RuntimeMode::ApprovalRequired;
    let mut h = start_running("goal-resume-settings", entries, mode.clone()).await;
    until(&mut h, is_finished).await;
    let resumed = h
        .session
        .goal_control(
            goat2_contracts::GoalControlAction::Resume,
            Some(goat2_contracts::RunId::new("run-goal")),
        )
        .await
        .unwrap();
    let turn = resumed.resumed_turn_id.unwrap();
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    h.session
        .set_config(&settings_with("gpt-6-sol", Some("low"), mode))
        .await
        .unwrap();
    let steer = h.session.steer(&turn, input("goat-input-2", "hi")).await;
    assert!(
        matches!(&steer, SteerResult::Declined { reason } if reason.contains("differ")),
        "{steer:?}"
    );
    h.session.shutdown().await;
}

// ---- lifecycle ----

#[tokio::test]
async fn a_shut_down_session_reports_itself_exited() {
    let t = load("codex-0.167.0/basic.json");
    let h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    assert!(!h.session.is_exited());
    h.session.shutdown().await;
    assert!(h.session.is_exited());
}

#[tokio::test]
async fn a_session_whose_process_died_reports_itself_exited() {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.push(Entry::RuntimeExit {
        status: goat2_engine_codex::transcript::ExitKind::Error,
        error: None,
    });
    let mut h = start(
        &synthetic("dies", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
    assert!(h.session.is_exited());
}

/// A Codex that ignores both a closed stdin and TERM is gone within the two second bound.
#[cfg(unix)]
#[tokio::test]
async fn force_shutdown_ends_a_stubborn_process_within_its_bound() {
    let scratch = GateScratch::new("force-shutdown");
    let wrapper = scratch.path("codex");
    test_script::write_script(
        &wrapper,
        &format!(
            "#!/bin/sh\ntrap '' TERM\n'{}' \"$@\"\nwhile :; do sleep 1; done\n",
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    );
    let t = load("codex-0.167.0/basic.json");
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        o.program = wrapper;
        o.kill_grace = Duration::from_secs(30);
    })
    .await;
    let group = h.session.process_group_id().unwrap();
    // Also while an ordinary stop already waits out its long grace.
    let started = std::time::Instant::now();
    tokio::join!(
        h.session.shutdown(),
        h.session.force_shutdown("stopped by force")
    );
    let took = started.elapsed();
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(h.session.is_exited());
    assert!(!goat2_engine_codex::process::group_exists(group as u32));
    let end = until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
    assert_eq!(
        end.iter()
            .filter(|e| matches!(e, EngineEvent::Exited { .. }))
            .count(),
        1
    );
    h.session.force_shutdown("again").await;
}

/// Codex died and left a child that ignores TERM: the wait for that group is cut short too.
#[cfg(unix)]
#[tokio::test]
async fn force_shutdown_cuts_short_the_end_of_a_process_that_died() {
    let scratch = GateScratch::new("force-after-close");
    let wrapper = scratch.path("codex");
    test_script::write_script(
        &wrapper,
        &format!(
            "#!/bin/sh\nsh -c 'trap \"\" TERM; while :; do sleep 1; done' </dev/null >/dev/null 2>&1 &\nexec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    );
    let t = load("codex-0.167.0/basic.json");
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.push(Entry::RuntimeExit {
        status: goat2_engine_codex::transcript::ExitKind::Error,
        error: None,
    });
    let mut h = start(
        &synthetic("dies-with-a-child", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |o| {
            o.program = wrapper;
            o.kill_grace = Duration::from_secs(30);
        },
    )
    .await;
    let group = h.session.process_group_id().unwrap();
    let limit = tokio::time::Instant::now() + Duration::from_secs(10);
    while !h.session.is_exited() {
        assert!(
            tokio::time::Instant::now() < limit,
            "the end was not noticed"
        );
        // discipline-allow: test-fixed-sleep poll tick of a bounded (10 s) wait for the exit flag
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let started = std::time::Instant::now();
    h.session.force_shutdown("stopped by force").await;
    let took = started.elapsed();
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(!goat2_engine_codex::process::group_exists(group as u32));
    until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
}

#[cfg(unix)]
fn install_fake(path: &std::path::Path) {
    let next = path.with_extension("next");
    let copied = std::process::Command::new("cp")
        .arg(env!("CARGO_BIN_EXE_goat2-fake-codex"))
        .arg(&next)
        .status()
        .unwrap();
    assert!(copied.success());
    std::fs::rename(next, path).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_session_names_its_program_and_goes_stale_when_the_binary_is_replaced() {
    let root = instance_root("running-program");
    let program = root.join("instance/codex");
    install_fake(&program);
    let t = load("codex-0.167.0/basic.json");
    let mut entries = t.entries.clone();
    for entry in &mut entries {
        if let Entry::EmitInbound { frame, .. } = entry
            && frame.pointer("/result/userAgent").is_some()
        {
            frame["result"]["userAgent"] = json!("goat2/0.180.0 (Linux; x86_64)");
        }
    }
    // A newer Codex gets more configuration than the recorded one did.
    for entry in &mut entries {
        if let Entry::ExpectOutbound {
            frame, wildcards, ..
        } = entry
            && frame["method"] == "thread/start"
        {
            wildcards.push("/params/config".into());
        }
    }
    let mut o = options(&synthetic("running-program", entries));
    o.program = program.clone();
    let mut s = spec(RuntimeMode::ApprovalRequired, None);
    s.instance = Some(instance_target(
        &root.join("instance"),
        &root.join("shared"),
    ));
    let h = CodexEngineFactory::new(o.clone())
        .start(s)
        .await
        .expect("start");
    let running = h.session.running_program().expect("a running program");
    assert_eq!(running.version.as_deref(), Some("0.180.0"));
    assert!(running.path.ends_with("codex"), "{}", running.path);
    assert!(
        !running.path.contains(&root.display().to_string()),
        "{}",
        running.path
    );
    assert_eq!(h.session.program_status(), ProgramStatus::Current);
    goat2_engine_codex::engine::launch_settings_changed("codex_2");
    assert_eq!(h.session.program_status(), ProgramStatus::Stale);
    h.session.shutdown().await;

    let mut s = spec(RuntimeMode::ApprovalRequired, None);
    s.instance = Some(instance_target(
        &root.join("instance"),
        &root.join("shared"),
    ));
    let h = CodexEngineFactory::new(o).start(s).await.expect("start");
    assert_eq!(h.session.program_status(), ProgramStatus::Current);
    install_fake(&program);
    assert_eq!(h.session.program_status(), ProgramStatus::Stale);
    std::fs::remove_file(&program).unwrap();
    assert_eq!(h.session.program_status(), ProgramStatus::Unknown);
    h.session.shutdown().await;
    std::fs::remove_dir_all(&root).unwrap();
}

// ---- approvals ----

#[tokio::test]
async fn a_subagents_file_change_approval_names_its_own_files() {
    let (mut entries, thread) = running_turn();
    let change = |path: &str| {
        json!({"type": "fileChange", "id": "fc-1", "status": "inProgress",
            "changes": [{"path": path, "kind": {"type": "update", "move_path": null}, "diff": ""}]})
    };
    entries.push(item_event(
        "item/completed",
        &thread,
        "turn-60",
        spawn_call("spawn-1", "completed", &thread, &["child-1"], json!({})),
    ));
    entries.push(child_turn_started("child-1", "ct-1"));
    // Both threads use the same item id.
    entries.push(item_event(
        "item/started",
        "child-1",
        "ct-1",
        change("/w/child.rs"),
    ));
    entries.push(item_event(
        "item/started",
        &thread,
        "turn-60",
        change("/w/parent.rs"),
    ));
    for (id, on, turn) in [(9, "child-1", "ct-1"), (10, thread.as_str(), "turn-60")] {
        entries.push(emit(
            json!({"id": id, "method": "item/fileChange/requestApproval", "params": {
                "threadId": on, "turnId": turn, "itemId": "fc-1", "startedAtMs": 1}}),
        ));
        entries.push(expect(json!({"id": id, "result": {"decision": "accept"}})));
    }
    let mut h = start_running("child-file-change", entries, RuntimeMode::ApprovalRequired).await;
    for wanted in ["update /w/child.rs", "update /w/parent.rs"] {
        let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
        let Some(EngineEvent::RequestOpened {
            key,
            item: Some(item),
            ..
        }) = opened.last()
        else {
            unreachable!()
        };
        let TurnItemBody::ApprovalRequest { prompt, .. } = &item.body else {
            panic!("{item:?}")
        };
        assert_eq!(prompt.as_deref(), Some(wanted));
        h.session
            .answer_request(key, answer(RequestOutcome::Accept))
            .await
            .unwrap();
    }
    h.session.shutdown().await;
}

/// "Always allow" of one command rule never lets every later command through.
#[tokio::test]
async fn an_always_allowed_rule_is_not_a_session_allowance_for_all_commands() {
    let (mut entries, thread) = running_turn();
    let decision =
        json!({"acceptWithExecpolicyAmendment": {"execpolicy_amendment": ["npm", "test"]}});
    entries.push(emit(
        json!({"id": 9, "method": "item/commandExecution/requestApproval", "params": {
            "threadId": thread, "turnId": "turn-60", "itemId": "c-9", "startedAtMs": 1,
            "command": "npm test",
            "availableDecisions": ["accept", "acceptForSession", decision, "cancel"]}}),
    ));
    entries.push(expect(json!({"id": 9, "result": {"decision": decision}})));
    entries.push(command_request(10, &thread, "turn-60", "c-10"));
    entries.push(expect(json!({"id": 10, "result": {"decision": "decline"}})));
    let mut h = start_running("always-rule", entries, RuntimeMode::ApprovalRequired).await;
    for outcome in [RequestOutcome::AcceptAlways, RequestOutcome::Decline] {
        let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
        let Some(EngineEvent::RequestOpened { key, .. }) = opened.last() else {
            unreachable!()
        };
        h.session
            .answer_request(key, answer(outcome))
            .await
            .unwrap();
    }
    h.session.shutdown().await;
}

#[tokio::test]
async fn a_secret_answer_reaches_codex_and_never_comes_back_in_an_event() {
    const SECRET: &str = "hunter2";
    let (mut entries, thread) = running_turn();
    entries.push(emit(
        json!({"id": 9, "method": "item/tool/requestUserInput", "params": {
            "threadId": thread, "turnId": "turn-60", "itemId": "q-9",
            "questions": [{"id": "pw", "header": "Password", "question": "Which password?",
                "isSecret": true, "options": null}]}}),
    ));
    entries.push(expect(
        json!({"id": 9, "result": {"answers": {"pw": {"answers": [SECRET]}}}}),
    ));
    for delta in ["use hun", "ter2 now", " and hunt"] {
        entries.push(emit(
            json!({"method": "item/agentMessage/delta", "params": {
            "threadId": thread, "turnId": "turn-60", "itemId": "m-1", "delta": delta}}),
        ));
    }
    entries.push(item_event(
        "item/completed",
        &thread,
        "turn-60",
        json!({"type": "commandExecution", "id": "c-1", "command": format!("login {SECRET}"),
            "commandActions": [], "status": "completed", "exitCode": 0,
            "aggregatedOutput": format!("used {SECRET}")}),
    ));
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    let mut h = start_running("secret-answer", entries, RuntimeMode::ApprovalRequired).await;
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened { key, .. }) = opened.last() else {
        unreachable!()
    };
    h.session
        .answer_request(
            key,
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: None,
                answers: json!({"pw": SECRET}).as_object().cloned(),
            },
        )
        .await
        .unwrap();
    let rest = until(&mut h, is_finished).await;
    assert!(
        rest.iter()
            .any(|e| matches!(e, EngineEvent::ItemCompleted { .. }))
    );
    assert!(!format!("{rest:?}").contains(SECRET), "{rest:#?}");
    // Nor in the live text put together, which is otherwise whole.
    let live: String = rest
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(live, "use [redacted] now and hunt");
    finish(h).await;
}

// ---- automatic review and operational notices ----

fn review(thread: &str, turn: &str, id: &str, item: Option<&str>, review: Value) -> Entry {
    emit(
        json!({"method": "item/autoApprovalReview/completed", "params": {
        "threadId": thread, "turnId": turn, "reviewId": id, "targetItemId": item,
        "startedAtMs": 1, "completedAtMs": 2, "decisionSource": "agent", "review": review,
        "action": {"type": "command", "command": "rm -rf /", "cwd": "/w", "source": "shell"}}}),
    )
}

fn finished_command(thread: &str, id: &str) -> Entry {
    item_event(
        "item/completed",
        thread,
        "turn-60",
        json!({"type": "commandExecution", "id": id, "command": "ls", "commandActions": [],
            "status": "completed", "exitCode": 0, "aggregatedOutput": "ok"}),
    )
}

#[tokio::test]
async fn automatic_reviews_mark_their_items_and_a_denial_is_told_once() {
    let (mut entries, thread) = running_turn();
    let approved = json!({"status": "approved", "riskLevel": "low"});
    let denied = json!({"status": "denied", "riskLevel": "critical",
        "rationale": format!("deletes everything with test-token-0123456789abcdef {}", "x".repeat(4000))});
    entries.push(review(&thread, "turn-60", "r-1", Some("c-ok"), approved));
    entries.push(finished_command(&thread, "c-ok"));
    entries.push(review(
        &thread,
        "turn-60",
        "r-2",
        Some("c-no"),
        denied.clone(),
    ));
    entries.push(review(&thread, "turn-60", "r-2", Some("c-no"), denied));
    entries.push(emit(
        json!({"method": "guardianWarning", "params": {"threadId": thread,
        "message": "Automatic approval review denied (risk: critical): deletes everything"}}),
    ));
    entries.push(emit(
        json!({"method": "guardianWarning", "params": {"threadId": thread,
        "message": "Automatic approval review is unavailable"}}),
    ));
    entries.push(finished_command(&thread, "c-no"));
    entries.push(finished_command(&thread, "c-plain"));
    for _ in 0..2 {
        entries.push(emit(
            json!({"method": "autoApprovalReview/strictReviewRequired",
            "params": {"threadId": thread, "turnId": "turn-60", "startedAtMs": 1}}),
        ));
    }
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    let mut h = start_running("auto-review", entries, RuntimeMode::Auto).await;
    let events = until(&mut h, is_finished).await;
    let decision = |id: &str| {
        events
            .iter()
            .find_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == id => {
                    Some(item.native_item_ref.as_ref().unwrap().auto_review)
                }
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(decision("c-ok"), Some(AutoReviewDecision::Approved));
    assert_eq!(decision("c-no"), Some(AutoReviewDecision::Denied));
    assert_eq!(decision("c-plain"), None);
    let notices = notices(&events);
    assert_eq!(notices.len(), 3, "{notices:#?}");
    let (denial, severity) = &notices[0];
    assert!(denial.contains("denied") && denial.contains("deletes everything"));
    assert!(!denial.contains("test-token-0123456789abcdef"), "{denial}");
    assert!(denial.chars().count() < 700, "{}", denial.len());
    assert_eq!(*severity, Some(NoticeSeverity::Warning));
    assert!(notices[1].0.contains("unavailable"), "{notices:#?}");
    assert!(notices[2].0.contains("strict review"), "{notices:#?}");
    finish(h).await;
}

/// Codex can send everything of a short turn before GOAT has read the turn/start answer.
#[tokio::test]
async fn a_warning_does_not_overtake_the_denial_it_follows() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let template = basic_turn_start_template(&thread);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    let mut turn = later_turn(&template, 60, &thread, "turn-60");
    let started = turn.pop().unwrap();
    let start_answer = turn.pop().unwrap();
    entries.extend(turn);
    entries.push(started);
    let denied = json!({"status": "denied"});
    entries.push(review(&thread, "turn-60", "r-1", None, denied));
    entries.push(emit(json!({"method": "guardianWarning", "params": {
        "threadId": thread, "message": "Reviews are paused"}})));
    entries.push(start_answer);
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    let mut h = start(
        &synthetic("warning-order", entries),
        RuntimeMode::Auto,
        None,
        |_| {},
    )
    .await;
    accepted(
        h.session
            .start_turn(input("goat-input-1", "hi"), &settings(RuntimeMode::Auto))
            .await,
    );
    let told = notices(&until(&mut h, is_finished).await);
    assert_eq!(told.len(), 2, "{told:#?}");
    assert!(told[0].0.contains("denied"), "{told:#?}");
    assert!(told[1].0.contains("paused"), "{told:#?}");
    finish(h).await;
}

#[tokio::test]
async fn a_reroute_and_a_server_that_did_not_start_are_told_in_the_turn() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let template = basic_turn_start_template(&thread);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    let status = |name: &str, status: &str, error: Value| {
        emit(
            json!({"method": "mcpServer/startupStatus/updated", "params": {
            "threadId": thread, "name": name, "status": status, "error": error}}),
        )
    };
    // Before any turn: kept for the first one, unless the server comes up meanwhile.
    entries.push(status(
        "docs",
        "failed",
        json!("exit 1, key sk-proj-0123456789abcdefghijklmnop"),
    ));
    entries.push(status("late", "failed", json!("timed out")));
    entries.push(status("late", "ready", Value::Null));
    entries.push(status("fine", "ready", Value::Null));
    entries.extend(later_turn(&template, 60, &thread, "turn-60"));
    for _ in 0..2 {
        entries.push(emit(
            json!({"method": "model/rerouted", "params": {"threadId": thread,
            "turnId": "turn-60", "fromModel": "gpt-6-luna", "toModel": "gpt-6-safe",
            "reason": "highRiskCyberActivity"}}),
        ));
    }
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    let mut h = start(
        &synthetic("operational-notices", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "hi"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let events = until(&mut h, is_finished).await;
    let notices = notices(&events);
    assert_eq!(notices.len(), 2, "{notices:#?}");
    let find = |text: &str| notices.iter().find(|(m, _)| m.contains(text)).unwrap();
    let docs = &find("docs").0;
    assert!(
        docs.contains("exit 1") && !docs.contains("sk-proj-0123"),
        "{docs}"
    );
    let rerouted = &find("gpt-6-safe").0;
    assert!(rerouted.contains("gpt-6-luna"), "{rerouted}");
    finish(h).await;
}
