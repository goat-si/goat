//! Wave 22-R R1: Stop, steer, follow-up mode, provider wait, compaction and starting label.

use super::*;

const STARTED: &str =
    r#"{"type":"run.started","runId":"r1","inputIds":["i1"],"at":"2026-12-22T01:00:00Z"}"#;
const ACCEPTED: &str = r#"{"type":"run.accepted","runId":"r1"}"#;

fn card(extra: &str) -> String {
    format!(
        r#"{{"type":"card_updated","card":{{"id":"t","status":"running","activeRunId":"r1","followUpMode":"steer","engineRef":{{"driver":"codex","id":"n"}}{extra}}}}}"#
    )
}

fn projector(events: &[&str]) -> ThreadControlFoldProjector {
    let mut projector = ThreadControlFoldProjector::new();
    for event in events {
        projector.apply_event_json(event).expect("event");
    }
    projector
}

fn queued(id: &str, text: &str, extra: &str) -> String {
    format!(
        r#"{{"type":"input.accepted","inputId":"{id}","text":"{text}","mode":"followup"{extra}}}"#
    )
}

// ---- Stop -------------------------------------------------------------------------------------

#[test]
fn a_stop_from_another_device_reads_stopping_then_offers_force_stop() {
    let stopping = card(
        r#","runStop":{"runId":"r1","requestedAt":"2026-12-22T01:00:05Z","background":false}"#,
    );
    let allowed = LocalTurnInput {
        can_force_stop: true,
        ..LocalTurnInput::default()
    };
    let mut p = projector(&[STARTED, ACCEPTED, &stopping]);
    let stop = p.turn_control(&allowed).run_stop.expect("stopping");
    assert_eq!(stop.phase, RunStopPhase::Stopping);
    assert_eq!(stop.label, "Stopping…");
    assert_eq!(stop.run_id.as_deref(), Some("r1"));
    assert!(!stop.can_force_stop && !stop.can_request_stop && !stop.is_local);

    let stuck = card(
        r#","runStop":{"runId":"r1","requestedAt":"2026-12-22T01:00:05Z","unresponsiveAt":"2026-12-22T01:00:15Z","background":false}"#,
    );
    p.apply_event_json(&stuck).expect("card");
    let stop = p.turn_control(&allowed).run_stop.expect("unresponsive");
    assert_eq!(stop.phase, RunStopPhase::Unresponsive);
    assert_eq!(stop.label, "Not responding to Stop");
    assert!(stop.can_force_stop && stop.can_request_stop);
    // The plain snapshot has no permission, so it never offers Force stop.
    assert!(!p.snapshot().turn.run_stop.expect("stop").can_force_stop);

    p.apply_event_json(r#"{"type":"run.finished","runId":"r1","outcome":"interrupted"}"#)
        .expect("finished");
    assert_eq!(p.turn_control(&allowed).run_stop, None);
}

#[test]
fn a_served_card_without_a_stop_clears_it_and_a_checkpoint_card_does_not() {
    let stopping = card(
        r#","runStop":{"runId":"r1","requestedAt":"2026-12-22T01:00:05Z","background":false}"#,
    );
    let mut p = projector(&[STARTED, &stopping]);
    p.apply_event_json(
        r#"{"type":"checkpoint","card":{"id":"t","status":"running","activeRunId":"r1"}}"#,
    )
    .expect("checkpoint");
    assert!(p.snapshot().turn.run_stop.is_some());
    p.apply_event_json(&card("")).expect("card");
    assert!(p.snapshot().turn.run_stop.is_none());
}

fn host_stop(run_id: &str, unresponsive: bool, background: bool) -> RunStopSignal {
    RunStopSignal {
        run_id: run_id.to_owned(),
        requested_at: "2026-12-22T01:00:05Z".to_owned(),
        unresponsive_at: unresponsive.then(|| "2026-12-22T01:00:15Z".to_owned()),
        background,
    }
}

#[test]
fn a_host_stop_counts_for_its_own_run_or_for_unanswered_background_work() {
    let base = RunStopInput {
        active_run_id: Some("r1".to_owned()),
        ..RunStopInput::default()
    };
    let with = |stop: RunStopSignal, input: &RunStopInput| {
        resolve_run_stop(&RunStopInput {
            host_stop: Some(stop),
            ..input.clone()
        })
    };
    assert!(with(host_stop("r1", false, false), &base).is_some());
    assert_eq!(with(host_stop("r0", true, false), &base), None);
    let fenced = RunStopInput {
        fenced: true,
        ..base.clone()
    };
    assert_eq!(with(host_stop("r1", true, false), &fenced), None);

    let idle = RunStopInput::default();
    assert_eq!(with(host_stop("r1", true, false), &idle), None);
    assert_eq!(with(host_stop("r1", false, true), &idle), None);
    let background = with(host_stop("r1", true, true), &idle).expect("background stop");
    assert!(background.background);
    let nothing_pending = RunStopInput {
        has_pending_background_work: Some(false),
        ..idle
    };
    assert_eq!(with(host_stop("r1", true, true), &nothing_pending), None);
}

#[test]
fn a_local_stop_shows_at_once_and_times_out_after_ten_seconds() {
    let input = RunStopInput {
        local_stop: Some(LocalStopRequest {
            run_id: Some("r1".to_owned()),
            requested_at_ms: 1_000,
        }),
        active_run_id: Some("r1".to_owned()),
        now_ms: 10_999,
        can_force_stop: true,
        ..RunStopInput::default()
    };
    let stop = resolve_run_stop(&input).expect("stopping");
    assert_eq!(stop.phase, RunStopPhase::Stopping);
    assert!(stop.is_local);
    assert_eq!(stop.recheck_at_ms, Some(11_000));
    let late = RunStopInput {
        now_ms: 11_000,
        ..input.clone()
    };
    let stop = resolve_run_stop(&late).expect("unresponsive");
    assert_eq!(stop.phase, RunStopPhase::Unresponsive);
    assert_eq!(stop.recheck_at_ms, None);
    // Only the host's word that the agent did not answer offers Force stop.
    assert!(!stop.can_force_stop && stop.can_request_stop);
    // The host's own word that the Stop is pending does not hide the timeout.
    let both = RunStopInput {
        host_stop: Some(host_stop("r1", false, false)),
        ..late
    };
    let stop = resolve_run_stop(&both).expect("unresponsive");
    assert_eq!(stop.phase, RunStopPhase::Unresponsive);
    assert!(!stop.is_local && !stop.can_force_stop);
    // Another run started, or the thread is idle again.
    for active in [Some("r2".to_owned()), None] {
        let gone = RunStopInput {
            active_run_id: active,
            ..input.clone()
        };
        assert_eq!(resolve_run_stop(&gone), None);
    }
    // Stop was pressed before the run had an id.
    let early = RunStopInput {
        local_stop: Some(LocalStopRequest {
            run_id: None,
            requested_at_ms: 1_000,
        }),
        active_run_id: None,
        thread_busy: true,
        ..input
    };
    assert_eq!(resolve_run_stop(&early).expect("early").run_id, None);
    // It says nothing about a run that shows up later.
    let later = RunStopInput {
        active_run_id: Some("r2".to_owned()),
        ..early
    };
    assert_eq!(resolve_run_stop(&later), None);
}

#[test]
fn force_stop_needs_support_permission_and_an_unanswered_stop() {
    assert!(force_stop_supported(Some("codex"), false, None));
    assert!(force_stop_supported(None, false, None));
    assert!(!force_stop_supported(Some("codex"), true, None));
    assert!(!force_stop_supported(Some("opencode"), false, None));
    assert!(force_stop_supported(Some("opencode"), false, Some(true)));
    let input = RunStopInput {
        host_stop: Some(host_stop("r1", true, false)),
        active_run_id: Some("r1".to_owned()),
        can_force_stop: true,
        driver: Some("opencode".to_owned()),
        ..RunStopInput::default()
    };
    assert!(!resolve_run_stop(&input).expect("stop").can_force_stop);
}

// ---- Steer ------------------------------------------------------------------------------------

#[test]
fn steering_follows_the_host_and_stops_at_a_stop_or_a_compaction() {
    let running = SteerInput {
        run_active: true,
        host_can_promote: Some(true),
        ..SteerInput::default()
    };
    assert_eq!(steer_block_reason(&running), None);
    let blocked = |change: fn(&mut SteerInput)| {
        let mut input = running.clone();
        change(&mut input);
        steer_block_reason(&input)
    };
    assert_eq!(blocked(|i| i.host_can_promote = None), None);
    assert_eq!(
        blocked(|i| i.host_can_promote = Some(false)),
        Some(SteerBlockReason::HostRefuses)
    );
    assert_eq!(
        blocked(|i| i.run_active = false),
        Some(SteerBlockReason::NoActiveRun)
    );
    assert_eq!(blocked(|i| i.fenced = true), Some(SteerBlockReason::Fenced));
    assert_eq!(
        blocked(|i| i.stop_requested = true),
        Some(SteerBlockReason::StopRequested)
    );
    assert_eq!(
        blocked(|i| i.run_starting = true),
        Some(SteerBlockReason::RunStarting)
    );
    assert_eq!(
        blocked(|i| i.compaction_running = true),
        Some(SteerBlockReason::Compacting)
    );
    assert_eq!(
        blocked(|i| i.supports_steering = Some(false)),
        Some(SteerBlockReason::NotSupported)
    );
    // A provider that says a steer leaves automatic compaction running still refuses it in /compact.
    assert_eq!(
        blocked(|i| {
            i.compaction_running = true;
            i.steers_during_compaction = true;
        }),
        None
    );
    assert_eq!(
        blocked(|i| {
            i.compact_command_active = true;
            i.steers_during_compaction = true;
        }),
        Some(SteerBlockReason::Compacting)
    );
}

#[test]
fn a_queued_message_with_its_own_model_cannot_be_steered() {
    let plain = queued("q1", "one", "");
    let own_model = queued(
        "q2",
        "two",
        r#","modelOverride":{"instanceId":"codex","model":"m"}"#,
    );
    let steers = card(r#","canPromoteToSteer":true"#);
    let mut p = projector(&[STARTED, ACCEPTED, &plain, &own_model, &steers]);
    let turn = p.snapshot().turn;
    assert!(turn.can_promote_to_steer);
    assert_eq!(turn.promotable_input_ids, ["q1"]);

    let stopping = card(
        r#","canPromoteToSteer":true,"runStop":{"runId":"r1","requestedAt":"2026-12-22T01:00:05Z","background":false}"#,
    );
    p.apply_event_json(&stopping).expect("card");
    let turn = p.snapshot().turn;
    assert!(!turn.can_promote_to_steer);
    assert_eq!(
        turn.steer_block_reason,
        Some(SteerBlockReason::StopRequested)
    );
    assert!(turn.promotable_input_ids.is_empty());
}

#[test]
fn a_card_alone_does_not_read_as_a_starting_run() {
    let turn = projector(&[&card("")]).snapshot().turn;
    assert!(turn.can_promote_to_steer);
    assert_eq!(turn.provider_starting_label, None);
    let turn = projector(&[STARTED, &card("")]).snapshot().turn;
    assert_eq!(turn.steer_block_reason, Some(SteerBlockReason::RunStarting));
}

// ---- Follow-up mode ---------------------------------------------------------------------------

fn follow_up(
    card: Option<&str>,
    setting: Option<FollowUpBehavior>,
    running: bool,
    alternate: bool,
) -> FollowUpMode {
    resolve_follow_up_mode(&FollowUpModeInput {
        card_follow_up_mode: card.map(str::to_owned),
        follow_up_behavior: setting,
        running,
        alternate_modifier: alternate,
        ..FollowUpModeInput::default()
    })
    .mode
}

#[test]
fn follow_up_mode_matches_the_shared_client_rule() {
    use FollowUpBehavior::{Queue, Steer as SteerSetting};
    use FollowUpMode::{Collect, Followup, Steer};
    // packages/goat2-client/src/followUpMode.test.ts
    for (card, setting, running, alternate, expected) in [
        (Some("steer"), None, false, false, Steer),
        (Some("collect"), None, false, false, Collect),
        (Some("followup"), None, false, false, Followup),
        (Some("later"), None, false, false, Followup),
        (None, None, false, false, Followup),
        (Some("steer"), Some(Queue), true, false, Followup),
        // A bot chat's card says followup: the person's setting still picks steer or queue.
        (Some("followup"), Some(SteerSetting), true, false, Steer),
        (Some("followup"), Some(Queue), true, false, Followup),
        (Some("steer"), Some(SteerSetting), true, false, Steer),
        (Some("followup"), Some(Queue), true, true, Steer),
        (Some("steer"), Some(SteerSetting), true, true, Followup),
        (Some("followup"), Some(SteerSetting), false, true, Followup),
        (Some("collect"), Some(SteerSetting), true, false, Collect),
        (Some("collect"), Some(Queue), true, true, Collect),
        (Some("steer"), None, true, false, Steer),
        (Some("followup"), None, true, false, Followup),
    ] {
        assert_eq!(
            follow_up(card, setting, running, alternate),
            expected,
            "{card:?} {setting:?} {running} {alternate}"
        );
    }
}

#[test]
fn a_steer_that_cannot_land_is_queued_and_an_approval_redirect_steers() {
    let steer = FollowUpModeInput {
        card_follow_up_mode: Some("followup".to_owned()),
        follow_up_behavior: Some(FollowUpBehavior::Steer),
        running: true,
        ..FollowUpModeInput::default()
    };
    let decision = resolve_follow_up_mode(&steer);
    assert_eq!(decision.mode.wire(), "steer");
    assert_eq!(decision.alternate_mode, Some(FollowUpMode::Followup));
    assert!(!decision.steer_unavailable);
    let blocked = resolve_follow_up_mode(&FollowUpModeInput {
        steer_blocked: true,
        ..steer.clone()
    });
    assert_eq!(blocked.mode.wire(), "followup");
    assert_eq!(blocked.alternate_mode, None);
    assert!(blocked.steer_unavailable);
    let redirect = resolve_follow_up_mode(&FollowUpModeInput {
        follow_up_behavior: Some(FollowUpBehavior::Queue),
        redirects_approval: true,
        ..steer
    });
    assert_eq!(redirect.mode, FollowUpMode::Steer);
}

#[test]
fn the_projector_reads_the_mode_from_cards_and_thread_lines() {
    let mut p = projector(&[
        r#"{"type":"thread.created","kind":"bot","followUpMode":"followup"}"#,
        STARTED,
        ACCEPTED,
    ]);
    let local = LocalTurnInput {
        follow_up_behavior: Some(FollowUpBehavior::Steer),
        ..LocalTurnInput::default()
    };
    assert_eq!(p.turn_control(&local).follow_up.mode, FollowUpMode::Steer);
    p.apply_event_json(r#"{"type":"thread.changed","followUpMode":"collect"}"#)
        .expect("changed");
    assert_eq!(p.turn_control(&local).follow_up.mode, FollowUpMode::Collect);
}

// ---- Provider wait ----------------------------------------------------------------------------

const RETRYING: &str = r#"{"state":"retrying","runId":"r1","failure":{"class":"transport_error","message":" stream disconnected "},"retry":{"attempt":2,"maxAttempts":5,"retryDelayMs":2000},"since":"2026-12-04T10:00:00.000Z","nextRetryAt":"2026-12-04T10:00:12.000Z","givesUpAt":"2026-12-04T10:15:12.000Z"}"#;

fn detail(wait: &ProviderWaitPresentation) -> String {
    let parts: Vec<String> = wait
        .detail_parts
        .iter()
        .map(|part| match &part.time {
            Some(time) => part.text.replace("{time}", &time[11..19]),
            None => part.text.clone(),
        })
        .collect();
    parts.join(" · ")
}

#[test]
fn a_provider_wait_uses_the_words_of_the_other_clients() {
    let wait = present_provider_wait_json(RETRYING, false, None)
        .expect("json")
        .expect("wait");
    assert_eq!(wait.state, ProviderWaitState::Retrying);
    assert_eq!(wait.tone, ProviderWaitTone::Warning);
    assert_eq!(wait.title, "Reconnecting to the model");
    assert_eq!(
        detail(&wait),
        "Attempt 2 of 5 · next try at 10:00:12 · gives up at 10:15:12 · stream disconnected"
    );
    assert_eq!((wait.attempt, wait.max_attempts), (Some(2), Some(5)));
    assert!(!wait.offer_recovery);

    let gave_up = r#"{"state":"exhausted","runId":"r1","failure":{"class":"usage_limit","message":"rate limited"},"since":"2026-12-04T10:00:00Z"}"#;
    let wait = present_provider_wait_json(gave_up, false, None)
        .expect("json")
        .expect("wait");
    assert_eq!(wait.title, "Still rate limited by the provider");
    assert_eq!(wait.tone, ProviderWaitTone::Error);
    assert_eq!(detail(&wait), "rate limited");
    assert!(wait.offer_recovery);
    assert_eq!(wait.run_id, "r1");

    for ignored in [
        "null",
        r#"{"state":"paused","runId":"r1","since":"2026-12-04T10:00:00Z"}"#,
    ] {
        assert_eq!(present_provider_wait_json(ignored, false, None), Ok(None));
    }
    assert!(present_provider_wait_json("{", false, None).is_err());
}

#[test]
fn silence_the_phone_can_contradict_is_not_shown() {
    let silent = r#"{"state":"silent","runId":"r1","since":"2026-12-04T10:00:00Z"}"#;
    let since = 1_796_378_400_000;
    let wait = present_provider_wait_json(silent, false, Some(since + 5_000))
        .expect("json")
        .expect("within the margin");
    assert_eq!(wait.title, "No response from the model");
    assert_eq!(detail(&wait), "Nothing since 10:00:00. Stop ends the turn.");
    assert_eq!(
        present_provider_wait_json(silent, false, Some(since + 5_001)),
        Ok(None)
    );
    assert_eq!(present_provider_wait_json(silent, true, None), Ok(None));

    let wait_card = card(&format!(r#","providerWait":{silent}"#));
    let mut p = projector(&[STARTED, ACCEPTED, &wait_card]);
    assert!(p.snapshot().turn.provider_wait.is_some());
    p.apply_event_json(r#"{"type":"item_started","item":{"id":"c1","runId":"r1","type":"command_execution","status":"running"}}"#)
        .expect("started");
    assert!(p.snapshot().turn.provider_wait.is_none());
    p.apply_event_json(r#"{"type":"item.completed","runId":"r1","item":{"id":"c1","runId":"r1","type":"command_execution","status":"completed"}}"#)
        .expect("completed");
    assert!(p.snapshot().turn.provider_wait.is_some());
}

#[test]
fn a_finished_run_ends_its_wait_unless_the_host_gave_up() {
    let finished = r#"{"type":"run.finished","runId":"r1","outcome":"failed"}"#;
    let retrying = card(&format!(r#","providerWait":{RETRYING}"#));
    let exhausted = retrying.replace("retrying", "exhausted");
    assert!(
        projector(&[STARTED, &retrying, finished])
            .snapshot()
            .turn
            .provider_wait
            .is_none()
    );
    let mut p = projector(&[STARTED, &exhausted, finished]);
    assert!(
        p.snapshot()
            .turn
            .provider_wait
            .expect("exhausted")
            .offer_recovery
    );
    p.apply_event_json(&card(r#","fenced":{"at":"x","reason":"y"}"#))
        .expect("fenced");
    assert!(p.snapshot().turn.provider_wait.is_none());
}

// ---- Compaction -------------------------------------------------------------------------------

#[test]
fn compaction_reads_active_then_completed_and_blocks_steering_meanwhile() {
    let mut p = projector(&[STARTED, ACCEPTED, &card(r#","canPromoteToSteer":true"#)]);
    p.apply_event_json(r#"{"type":"item_started","item":{"id":"k1","runId":"r1","type":"compaction","status":"running"}}"#)
        .expect("started");
    let turn = p.snapshot().turn;
    let compaction = turn.compaction.expect("active");
    assert_eq!(compaction.phase, CompactionPhase::Compacting);
    assert_eq!(compaction.label, "Compacting context");
    assert_eq!(turn.steer_block_reason, Some(SteerBlockReason::Compacting));

    p.apply_event_json(r#"{"type":"item.completed","runId":"r1","item":{"id":"k1","runId":"r1","type":"compaction","status":"completed","beforeTokenCount":293611,"afterTokenCount":12250}}"#)
        .expect("completed");
    // A late copy of the started frame does not bring it back.
    p.apply_event_json(r#"{"type":"item_started","item":{"id":"k1","runId":"r1","type":"compaction","status":"running"}}"#)
        .expect("late");
    let turn = p.snapshot().turn;
    let compaction = turn.compaction.expect("completed");
    assert_eq!(compaction.phase, CompactionPhase::Completed);
    assert_eq!(
        compaction.label,
        "Conversation compacted 294K → 12.3K tokens"
    );
    assert!(turn.can_promote_to_steer);

    p.apply_event_json(r#"{"type":"run.finished","runId":"r1","outcome":"completed"}"#)
        .expect("finished");
    assert!(p.snapshot().turn.compaction.is_some());
    p.apply_event_json(r#"{"type":"run.started","runId":"r2","inputIds":[]}"#)
        .expect("next");
    assert!(p.snapshot().turn.compaction.is_none());
}

#[test]
fn a_compact_command_counts_before_the_provider_reports_it() {
    let command = queued("i1", "/compact", "");
    let mut p = projector(&[&command, STARTED, ACCEPTED]);
    let turn = p.snapshot().turn;
    assert_eq!(
        turn.compaction.expect("active").phase,
        CompactionPhase::Compacting
    );
    assert!(!turn.can_promote_to_steer);
    p.apply_event_json(r#"{"type":"run.finished","runId":"r1","outcome":"failed"}"#)
        .expect("finished");
    assert!(p.snapshot().turn.compaction.is_none());

    let with_file = queued("i1", "/compact", r#","attachments":[{"id":"a"}]"#);
    assert!(
        projector(&[&with_file, STARTED])
            .snapshot()
            .turn
            .compaction
            .is_none()
    );
}

#[test]
fn a_reset_drops_live_items_and_a_checkpoint_keeps_them() {
    let steers = |events: &[&str]| projector(events).snapshot().turn.can_promote_to_steer;
    let running = r#"{"type":"item_started","item":{"id":"k1","runId":"r1","type":"compaction","status":"running"}}"#;
    let checkpoint =
        r#"{"type":"checkpoint","fold":{"activeRunId":"r1","activeRunReachedEngine":true}}"#;
    assert!(!steers(&[STARTED, ACCEPTED, running, checkpoint]));
    // After a reset the host sends every running item again, so an old one is not kept.
    let reset = r#"{"type":"thread_reset"}"#;
    assert!(steers(&[STARTED, ACCEPTED, running, reset, checkpoint]));
    assert!(!steers(&[STARTED, ACCEPTED, reset, checkpoint, running]));
}

#[test]
fn frames_of_another_run_change_nothing_in_this_one() {
    let started = r#"{"type":"item_started","item":{"id":"c1","runId":"RUN","type":"command_execution","status":"running"}}"#;
    let silent =
        card(r#","providerWait":{"state":"silent","runId":"r1","since":"2026-12-04T10:00:00Z"}"#);
    let turn = |run: &str| {
        projector(&[STARTED, ACCEPTED, &silent, &started.replace("RUN", run)])
            .snapshot()
            .turn
    };
    assert!(turn("r1").provider_wait.is_none());
    assert_eq!(turn("r1").provider_starting_label, None);
    assert!(turn("r0").provider_wait.is_some());
    assert!(turn("r0").provider_starting_label.is_some());
    // A frame can arrive before the line that starts its run.
    let early = projector(&[&started.replace("RUN", "r1"), STARTED]);
    assert_eq!(early.snapshot().turn.provider_starting_label, None);
}

#[test]
fn a_compact_turn_stays_one_after_a_reset() {
    let command = queued("i1", "/compact", "");
    let delivered = r#"{"type":"input.delivered","inputId":"i1","runId":"r1","as":"turn","outcome":"accepted"}"#;
    let reset = r#"{"type":"thread_reset"}"#;
    let checkpoint =
        r#"{"type":"checkpoint","fold":{"activeRunId":"r1","activeRunReachedEngine":true}}"#;
    let mut p = projector(&[&command, STARTED, delivered, reset, checkpoint]);
    let turn = p.snapshot().turn;
    assert_eq!(turn.steer_block_reason, Some(SteerBlockReason::Compacting));
    assert!(turn.compaction.is_some());
    // The replay can also show that another run is active by now.
    p.apply_event_json(reset).expect("reset");
    p.apply_event_json(&checkpoint.replace("r1", "r2"))
        .expect("checkpoint");
    assert!(p.snapshot().turn.compaction.is_none());
}

#[test]
fn a_late_start_does_not_undo_a_finished_compaction() {
    let running = r#"{"type":"item_started","item":{"id":"k1","runId":"r1","type":"compaction","status":"running"}}"#;
    let done = r#"{"type":"item.completed","runId":"r1","item":{"id":"k1","type":"compaction","status":"completed"}}"#;
    let finished = r#"{"type":"run.finished","runId":"r1","outcome":"completed"}"#;
    let turn = projector(&[STARTED, running, done, finished, running])
        .snapshot()
        .turn;
    assert_eq!(
        turn.compaction.map(|state| state.phase),
        Some(CompactionPhase::Completed)
    );
}

#[test]
fn a_provider_switch_forgets_the_old_driver() {
    let mut p = projector(&[&card("")]);
    p.apply_event_json(r#"{"type":"provider.switched","contextHandoffId":"h"}"#)
        .expect("switched");
    p.apply_event_json(STARTED).expect("started");
    let local = LocalTurnInput {
        driver: Some("claudeAgent".to_owned()),
        ..LocalTurnInput::default()
    };
    let label = |p: &ThreadControlFoldProjector| p.turn_control(&local).provider_starting_label;
    assert_eq!(label(&p).as_deref(), Some("Starting Claude"));
    p.apply_event_json(&card("")).expect("card");
    assert_eq!(label(&p).as_deref(), Some("Starting Codex"));
    p.apply_event_json(
        r#"{"type":"card_updated","card":{"id":"t","activeRunId":"r1","engineRef":null}}"#,
    )
    .expect("card");
    assert_eq!(label(&p).as_deref(), Some("Starting Claude"));
}

#[test]
fn only_the_message_that_starts_a_turn_makes_it_a_compaction() {
    let message = |intent: &str| {
        let item = format!(
            r#"{{"type":"item.completed","runId":"r1","item":{{"id":"u","type":"user_message","inputIntent":"{intent}","text":"/compact","attachments":[],"status":"completed"}}}}"#
        );
        projector(&[STARTED, &item]).snapshot().turn.compaction
    };
    assert!(message("turn_start").is_some());
    assert!(message("queued_turn").is_some());
    assert!(message("steer").is_none());
    assert!(message("promoted_queued_to_steer").is_none());
}

#[test]
fn compaction_labels_name_every_ending() {
    for (status, phase, label) in [
        (
            "completed",
            CompactionPhase::Completed,
            "Conversation compacted",
        ),
        (
            "failed",
            CompactionPhase::Failed,
            "Context compaction failed",
        ),
        (
            "cancelled",
            CompactionPhase::Stopped,
            "Context compaction stopped",
        ),
        (
            "interrupted",
            CompactionPhase::Stopped,
            "Context compaction stopped",
        ),
        ("waiting", CompactionPhase::Compacting, "Compacting context"),
    ] {
        let state = compaction_state(status, None, None);
        assert_eq!(
            (state.phase, state.label.as_str()),
            (phase, label),
            "{status}"
        );
    }
}

#[test]
fn token_counts_match_format_tokens() {
    for (value, label) in [
        (0, "0"),
        (999, "999"),
        (1_000, "1K"),
        (1_500, "1.50K"),
        (12_250, "12.3K"),
        (200_000, "200K"),
        (999_499, "999K"),
        (999_999, "1M"),
        (1_250_000, "1.25M"),
    ] {
        assert_eq!(format_token_count(value), label, "{value}");
    }
}

#[test]
fn compact_commands_follow_the_host_per_driver() {
    for (text, driver, expected) in [
        ("/compact", "codex", true),
        ("/COMPACT keep the plan", "claudeAgent", true),
        (" /compact", "codex", false),
        ("/compacted", "codex", false),
        ("  /compact now", "pi", true),
        ("/COMPACT", "pi", false),
        ("/comp\u{e9}ct", "codex", false),
    ] {
        assert_eq!(
            is_compact_command(text, Some(driver)),
            expected,
            "{text} {driver}"
        );
    }
}

const USAGE_AT: i64 = 1_000_000;
const RETURNED: i64 = USAGE_AT + 9 * 3_600_000;

fn stale() -> CompactBeforeSendInput {
    CompactBeforeSendInput {
        driver: Some("claudeAgent".to_owned()),
        idle_compaction: IdleCompactionMode::OnReturn,
        supports_compact_command: true,
        thread_idle: true,
        has_conversation: true,
        used_tokens: Some(293_611),
        usage_updated_at_ms: Some(USAGE_AT),
        now_ms: RETURNED,
        ..CompactBeforeSendInput::default()
    }
}

#[test]
fn a_stale_claude_thread_compacts_before_the_next_send() {
    let decision = compact_before_send(&stale());
    assert_eq!(decision.tokens, Some(293_611));
    assert!(decision.compacts);
    assert_eq!(
        decision.notice.as_deref(),
        Some("Your next message compacts 294K tokens of history first.")
    );
    let keeps = compact_before_send(&CompactBeforeSendInput {
        keep_full_history: true,
        ..stale()
    });
    assert!(!keeps.compacts);
    assert_eq!(
        keeps.notice.as_deref(),
        Some("Your next message keeps all 294K tokens of history.")
    );
}

#[test]
fn compact_before_send_refuses_what_the_other_clients_refuse() {
    // packages/client-runtime/src/state/contextWindow.test.ts
    type Change = fn(&mut CompactBeforeSendInput);
    let cases: [(Change, CompactBeforeSendBlock); 12] = [
        (
            |i| i.now_ms = USAGE_AT + 3_600_000,
            CompactBeforeSendBlock::Recent,
        ),
        (
            |i| i.used_tokens = Some(150_000),
            CompactBeforeSendBlock::SmallContext,
        ),
        (
            |i| i.used_tokens = None,
            CompactBeforeSendBlock::UnknownUsage,
        ),
        (
            |i| i.idle_compaction = IdleCompactionMode::Off,
            CompactBeforeSendBlock::Off,
        ),
        (
            |i| i.driver = Some("codex".to_owned()),
            CompactBeforeSendBlock::Provider,
        ),
        (
            |i| i.supports_compact_command = false,
            CompactBeforeSendBlock::Provider,
        ),
        (
            |i| i.has_pending_handoff = true,
            CompactBeforeSendBlock::Handoff,
        ),
        (|i| i.dismissed = true, CompactBeforeSendBlock::Dismissed),
        (|i| i.queue_held = true, CompactBeforeSendBlock::QueueHeld),
        (
            |i| i.has_open_request = true,
            CompactBeforeSendBlock::OpenRequest,
        ),
        (|i| i.thread_idle = false, CompactBeforeSendBlock::Busy),
        (
            |i| i.has_conversation = false,
            CompactBeforeSendBlock::NoConversation,
        ),
    ];
    for (change, block) in cases {
        let mut input = stale();
        change(&mut input);
        let decision = compact_before_send(&input);
        assert_eq!(decision.block, Some(block));
        assert_eq!((decision.tokens, decision.compacts), (None, false));
    }
    let typed = CompactBeforeSendInput {
        text: "/compact keep the plan".to_owned(),
        ..stale()
    };
    assert_eq!(
        compact_before_send(&typed).block,
        Some(CompactBeforeSendBlock::CompactCommand)
    );
}

#[test]
fn the_offer_starts_when_the_cache_has_expired_and_a_newer_compaction_counts() {
    let recent = CompactBeforeSendInput {
        now_ms: USAGE_AT,
        ..stale()
    };
    assert_eq!(
        compact_before_send(&recent).eligible_at_ms,
        Some(USAGE_AT + 70 * 60_000)
    );
    let short_cache = CompactBeforeSendInput {
        prompt_cache_ttl_ms: Some(300_000),
        now_ms: USAGE_AT + 300_000,
        ..stale()
    };
    assert!(compact_before_send(&short_cache).compacts);
    let compacted = CompactBeforeSendInput {
        compacted_at_ms: Some(USAGE_AT + 1),
        compacted_tokens: Some(40_000),
        ..stale()
    };
    assert_eq!(
        compact_before_send(&compacted).block,
        Some(CompactBeforeSendBlock::SmallContext)
    );
    let older = CompactBeforeSendInput {
        compacted_at_ms: Some(USAGE_AT - 1),
        compacted_tokens: Some(40_000),
        ..stale()
    };
    assert!(compact_before_send(&older).compacts);
}

#[test]
fn idle_compaction_reads_the_instance_then_the_environment() {
    for (settings, expected) in [
        ("{}", IdleCompactionMode::OnReturn),
        (
            r#"{"compactIdleThreads":true}"#,
            IdleCompactionMode::BeforeCacheExpires,
        ),
        (r#"{"compactIdleThreads":"off"}"#, IdleCompactionMode::Off),
        (
            r#"{"compactIdleThreads":true,"idleCompaction":"off"}"#,
            IdleCompactionMode::Off,
        ),
        (
            r#"{"idleCompaction":"onReturn","providerInstances":{"claude":{"config":{"idleCompaction":"off"}}}}"#,
            IdleCompactionMode::Off,
        ),
        (
            r#"{"idleCompaction":"off","providerInstances":{"claude":{"config":{"idleCompaction":"default"}}}}"#,
            IdleCompactionMode::Off,
        ),
    ] {
        assert_eq!(
            resolve_idle_compaction(settings, "claude"),
            Ok(expected),
            "{settings}"
        );
    }
    assert!(resolve_idle_compaction("[]", "claude").is_err());
}

#[test]
fn a_dismissed_resume_question_is_recognised() {
    let question =
        "This session is 1h 30m old and uses 250,000 tokens. Compact it before continuing?";
    let answers = |answer: &str| format!(r#"{{"{question}":"{answer}"}}"#);
    assert_eq!(
        resume_compaction_dismissed(&answers("Don't ask again")),
        Ok(true)
    );
    assert_eq!(
        resume_compaction_dismissed(&answers("Compact and continue")),
        Ok(false)
    );
    assert_eq!(
        resume_compaction_dismissed(r#"{"Proceed?":"Don't ask again"}"#),
        Ok(false)
    );
    let short = question.replace("1h 30m", "45m").replace("250,000", "900");
    assert_eq!(
        resume_compaction_dismissed(&format!(r#"{{"{short}":"Don't ask again"}}"#)),
        Ok(true)
    );
}

// ---- Starting label ---------------------------------------------------------------------------

#[test]
fn the_starting_label_names_the_provider() {
    for (driver, name, label) in [
        (Some("claudeAgent"), None, "Starting Claude"),
        (Some("codex"), Some("Work"), "Starting Codex"),
        (Some("muse"), None, "Starting Muse Code"),
        (Some("omo"), None, "Starting OmO"),
        (Some("acpRegistry"), Some(" My Agent "), "Starting My Agent"),
        (Some("acpRegistry"), None, "Starting"),
        (Some("acpRegistry"), Some("  "), "Starting"),
        (None, Some("Work"), "Starting"),
    ] {
        assert_eq!(
            provider_starting_label(driver, name),
            label,
            "{driver:?} {name:?}"
        );
    }
}

#[test]
fn the_starting_label_ends_with_the_first_sign_of_the_turn() {
    let started = [STARTED, ACCEPTED];
    let label = |events: &[&str]| {
        let mut p = projector(&started);
        p.apply_event_json(&card("")).expect("card");
        for event in events {
            p.apply_event_json(event).expect("event");
        }
        p.snapshot().turn.provider_starting_label
    };
    assert_eq!(label(&[]).as_deref(), Some("Starting Codex"));
    let user = r#"{"type":"item.completed","runId":"r1","item":{"id":"u","type":"user_message","text":"hi","status":"completed"}}"#;
    assert_eq!(label(&[user]).as_deref(), Some("Starting Codex"));
    for seen in [
        r#"{"type":"text_append","itemId":"a","offset":0,"text":"H"}"#,
        r#"{"type":"item_started","item":{"id":"c","runId":"r1","type":"reasoning","status":"running"}}"#,
        r#"{"type":"item.completed","runId":"r1","item":{"id":"c","type":"reasoning","status":"completed"}}"#,
        r#"{"type":"run.finished","runId":"r1","outcome":"completed"}"#,
    ] {
        assert_eq!(label(&[seen]), None, "{seen}");
    }
}

#[test]
fn a_checkpoint_of_a_run_the_engine_took_shows_no_starting_label() {
    let load = |reached: bool| {
        let mut p = ThreadControlFoldProjector::new();
        p.apply_checkpoint_fold_json(
            &format!(r#"{{"activeRunId":"r1","activeRunReachedEngine":{reached}}}"#),
            Some(r#"{"id":"t","status":"running","activeRunId":"r1","engineRef":{"driver":"grok","id":"n"}}"#),
        )
        .expect("fold");
        p.snapshot().turn.provider_starting_label
    };
    assert_eq!(load(true), None);
    assert_eq!(load(false).as_deref(), Some("Starting Grok"));
}
