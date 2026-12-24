use super::reducer::*;

const EPOCH: u64 = 7;

fn at(ms: u64) -> Moment {
    Moment {
        mono_ms: ms,
        wall_ms: 1_000_000 + ms,
    }
}

fn sample(ms: u64) -> Sample {
    Sample {
        at: at(ms),
        output_seq: 1,
        exit: None,
        prompt: None,
        program: None,
        footer: None,
        title: None,
    }
}

fn program(ms: u64, report: ProgramReport) -> Sample {
    Sample {
        program: Some(report),
        ..sample(ms)
    }
}

/// A reducer past its startup time, with regular ticks and no evidence.
fn started() -> ActivityReducer {
    let mut reducer = ActivityReducer::new(EPOCH, at(0));
    for ms in (5_000..=40_000).step_by(5_000) {
        let _ = reducer.tick(at(ms));
    }
    reducer
}

fn seen(reducer: &mut ActivityReducer, sample: Sample) -> (TerminalActivity, Cause) {
    let report = reducer.observe(EPOCH, sample).report;
    (report.activity, report.cause)
}

#[test]
fn evidence_counts_in_the_fixed_order() {
    use TerminalActivity as A;
    let mut all = Sample {
        exit: Some(ExitFacts {
            code: Some(1),
            signal: None,
            completed: false,
        }),
        prompt: Some(PromptKind::Approval),
        program: Some(ProgramReport::Error),
        footer: Some(ScreenHint::Working),
        title: Some(ScreenHint::Idle),
        ..sample(41_000)
    };
    assert_eq!(seen(&mut started(), all), (A::Failed, Cause::Exit));
    all.exit = None;
    assert_eq!(
        seen(&mut started(), all),
        (A::BlockedApproval, Cause::Prompt)
    );
    all.prompt = None;
    assert_eq!(seen(&mut started(), all), (A::Failed, Cause::Program));
    all.program = None;
    assert_eq!(seen(&mut started(), all), (A::Working, Cause::Footer));
    all.footer = None;
    all.title = Some(ScreenHint::Working);
    assert_eq!(seen(&mut started(), all), (A::Working, Cause::Title));
    all.title = None;
    assert_eq!(seen(&mut started(), all), (A::Unknown, Cause::NoEvidence));
}

#[test]
fn only_a_permission_request_is_an_approval() {
    use TerminalActivity as A;
    for (report, activity) in [
        (ProgramReport::BlockedPermission, A::BlockedApproval),
        (ProgramReport::Blocked, A::BlockedQuestion),
    ] {
        assert_eq!(
            seen(&mut started(), program(41_000, report)),
            (activity, Cause::Program)
        );
    }
}

#[test]
fn silence_makes_working_unknown_and_never_done() {
    let mut reducer = started();
    assert_eq!(
        seen(&mut reducer, program(41_000, ProgramReport::Working)).0,
        TerminalActivity::Working
    );
    let mut last = reducer.report();
    for ms in (42_000..400_000).step_by(1_000) {
        // Reading the same screen again is silence too.
        last = if ms % 2_000 == 0 {
            reducer
                .observe(EPOCH, program(ms, ProgramReport::Working))
                .report
        } else {
            reducer.tick(at(ms)).report
        };
        assert_ne!(last.activity, TerminalActivity::Done);
        assert_ne!(last.activity, TerminalActivity::Idle);
        let silent = ms - 41_000 >= SILENCE_MS;
        assert_eq!(last.stale, silent, "at {ms}");
        assert_eq!(
            last.activity == TerminalActivity::Unknown,
            silent,
            "at {ms}"
        );
    }
    assert_eq!(last.cause, Cause::Silence);
    // New output says that it still works.
    let mut moved = program(400_000, ProgramReport::Working);
    moved.output_seq = 2;
    assert_eq!(seen(&mut reducer, moved).0, TerminalActivity::Working);
}

#[test]
fn a_prompt_waits_for_its_person_however_long_that_takes() {
    let mut reducer = started();
    let prompt = Sample {
        prompt: Some(PromptKind::Question),
        ..sample(41_000)
    };
    let _ = reducer.observe(EPOCH, prompt);
    for ms in (42_000..200_000).step_by(1_000) {
        let _ = reducer.tick(at(ms));
    }
    let report = reducer.report();
    assert_eq!(report.activity, TerminalActivity::BlockedQuestion);
    assert!(report.stale);
}

#[test]
fn a_clean_exit_is_done_only_with_a_completion_marker() {
    use TerminalActivity as A;
    let exit = |code, signal, completed| Sample {
        exit: Some(ExitFacts {
            code,
            signal,
            completed,
        }),
        // The last report before the exit does not turn it into done.
        program: Some(ProgramReport::Done),
        ..sample(41_000)
    };
    for (facts, expected) in [
        (exit(Some(0), None, false), (A::Unknown, Cause::Detached)),
        (exit(None, None, true), (A::Unknown, Cause::Detached)),
        (exit(Some(0), None, true), (A::Done, Cause::Exit)),
        (exit(Some(2), None, true), (A::Failed, Cause::Exit)),
        (exit(None, Some(9), true), (A::Failed, Cause::Exit)),
        (exit(Some(0), Some(15), true), (A::Failed, Cause::Exit)),
    ] {
        let mut reducer = started();
        let reduction = reducer.observe(EPOCH, facts);
        assert_eq!(
            (reduction.report.activity, reduction.report.cause),
            expected
        );
        assert_eq!(reduction.void_tickets, Some(TicketsVoid::Exit));
        // Nothing after the exit counts.
        assert_eq!(
            seen(&mut reducer, program(42_000, ProgramReport::Working)),
            expected
        );
        assert_eq!(reducer.tick(at(500_000)).void_tickets, None);
    }
}

#[test]
fn rest_needs_two_samples_apart() {
    use TerminalActivity as A;
    let mut reducer = started();
    let _ = reducer.observe(EPOCH, program(41_000, ProgramReport::Working));
    for ms in [41_100, 41_100, 41_100 + REST_SAMPLE_GAP_MS - 1] {
        assert_eq!(
            seen(&mut reducer, program(ms, ProgramReport::Done)).0,
            A::Working
        );
    }
    // Time alone is not a second sample.
    assert_eq!(reducer.tick(at(45_000)).report.activity, A::Working);
    assert_eq!(
        seen(&mut reducer, program(45_001, ProgramReport::Done)),
        (A::Done, Cause::Program)
    );

    // Work in between starts the count again.
    let mut reducer = started();
    let _ = reducer.observe(EPOCH, program(41_000, ProgramReport::Idle));
    let _ = reducer.observe(EPOCH, program(41_500, ProgramReport::Working));
    assert_eq!(
        seen(&mut reducer, program(42_000, ProgramReport::Idle)).0,
        A::Working
    );
}

#[test]
fn a_second_sample_that_never_comes_does_not_keep_work_on_screen() {
    let mut reducer = started();
    let _ = reducer.observe(EPOCH, program(41_000, ProgramReport::Working));
    let _ = reducer.observe(EPOCH, program(42_000, ProgramReport::Idle));
    for ms in (43_000..42_000 + SILENCE_MS).step_by(1_000) {
        assert_eq!(
            reducer.tick(at(ms)).report.activity,
            TerminalActivity::Working
        );
    }
    let report = reducer.tick(at(42_000 + SILENCE_MS)).report;
    assert_eq!(
        (report.activity, report.cause, report.stale),
        (TerminalActivity::Unknown, Cause::Settling, true)
    );
}

#[test]
fn an_exit_counts_even_when_it_is_older_than_the_last_tick() {
    let mut reducer = started();
    let _ = reducer.observe(EPOCH, program(41_000, ProgramReport::Working));
    let _ = reducer.tick(at(42_000));
    let mut exit = program(41_999, ProgramReport::Working);
    exit.exit = Some(ExitFacts {
        code: Some(1),
        signal: None,
        completed: false,
    });
    let reduction = reducer.observe(EPOCH, exit);
    assert_eq!(reduction.report.activity, TerminalActivity::Failed);
    assert_eq!(reduction.void_tickets, Some(TicketsVoid::Exit));
}

#[test]
fn a_prompt_that_is_gone_is_not_shown_while_rest_settles() {
    let mut reducer = started();
    let _ = reducer.observe(
        EPOCH,
        Sample {
            prompt: Some(PromptKind::Approval),
            ..sample(41_000)
        },
    );
    assert_eq!(
        seen(&mut reducer, program(41_500, ProgramReport::Idle)),
        (TerminalActivity::Unknown, Cause::Settling)
    );
}

#[test]
fn startup_hides_rest_but_not_work_or_prompts() {
    use TerminalActivity as A;
    let mut reducer = ActivityReducer::new(EPOCH, at(0));
    for ms in (1_000..STARTUP_SUPPRESSION_MS).step_by(1_000) {
        assert_eq!(
            seen(&mut reducer, program(ms, ProgramReport::Idle)),
            (A::Unknown, Cause::Starting),
            "at {ms}"
        );
    }
    // Already sampled twice: the end of the startup time is enough.
    assert_eq!(
        reducer.tick(at(STARTUP_SUPPRESSION_MS)).report.activity,
        A::Idle
    );

    let mut reducer = ActivityReducer::new(EPOCH, at(0));
    assert_eq!(
        seen(&mut reducer, program(500, ProgramReport::Working)).0,
        A::Working
    );
    let prompt = Sample {
        prompt: Some(PromptKind::Approval),
        ..sample(1_000)
    };
    assert_eq!(seen(&mut reducer, prompt).0, A::BlockedApproval);
}

#[test]
fn waking_up_voids_tickets_and_evidence() {
    let blocked = Sample {
        prompt: Some(PromptKind::Approval),
        ..sample(41_000)
    };
    // The monotonic clock ran on, stood still, or the wall clock was set back.
    for moment in [
        at(41_000 + WAKE_JUMP_MS + 1),
        Moment {
            mono_ms: 41_100,
            wall_ms: 1_041_100 + WAKE_JUMP_MS + 1,
        },
        Moment {
            mono_ms: 41_100,
            wall_ms: 1_000_000,
        },
    ] {
        let mut reducer = started();
        let _ = reducer.observe(EPOCH, blocked);
        let reduction = reducer.tick(moment);
        assert_eq!(
            reduction.void_tickets,
            Some(TicketsVoid::Woke),
            "{moment:?}"
        );
        assert_eq!(
            (reduction.report.activity, reduction.report.cause),
            (TerminalActivity::Unknown, Cause::Woke)
        );
    }
    let mut reducer = started();
    let _ = reducer.observe(EPOCH, blocked);
    assert_eq!(reducer.tick(at(41_000 + WAKE_JUMP_MS)).void_tickets, None);

    // The first call after the wake may be a fresh sample: it counts, the old tickets do not.
    let mut reducer = started();
    let _ = reducer.observe(EPOCH, blocked);
    let reduction = reducer.observe(
        EPOCH,
        Sample {
            at: at(90_000),
            ..blocked
        },
    );
    assert_eq!(reduction.void_tickets, Some(TicketsVoid::Woke));
    assert_eq!(reduction.report.activity, TerminalActivity::BlockedApproval);
}

#[test]
fn losing_events_or_falling_256_behind_voids_tickets_and_evidence() {
    for lag in [
        EventLag { queued: 0, lost: 1 },
        EventLag {
            queued: EVENT_LAG_LIMIT,
            lost: 0,
        },
    ] {
        let mut reducer = started();
        let _ = reducer.observe(EPOCH, program(41_000, ProgramReport::Working));
        let reduction = reducer.observe_lag(lag);
        assert_eq!(reduction.void_tickets, Some(TicketsVoid::EventsLost));
        assert_eq!(reduction.report.cause, Cause::EventsLost);
        // The old evidence does not come back by itself.
        assert_eq!(reducer.tick(at(42_000)).report.cause, Cause::EventsLost);
    }
    let mut reducer = started();
    let _ = reducer.observe(EPOCH, program(41_000, ProgramReport::Working));
    let near = EventLag {
        queued: EVENT_LAG_LIMIT - 1,
        lost: 0,
    };
    assert_eq!(reducer.observe_lag(near).void_tickets, None);
    assert_eq!(reducer.report().activity, TerminalActivity::Working);
}

#[test]
fn epochs_do_not_mix() {
    let mut reducer = started();
    let _ = reducer.observe(EPOCH, program(41_000, ProgramReport::Working));
    let reduction = reducer.begin_epoch(EPOCH + 1, at(42_000));
    assert_eq!(reduction.void_tickets, Some(TicketsVoid::NewEpoch));
    assert_eq!(reduction.report.activity, TerminalActivity::Unknown);
    // A late sample of the old epoch, and one from before the new epoch began.
    let late = reducer.observe(EPOCH, program(43_000, ProgramReport::Done));
    assert_eq!(late.report.cause, Cause::NoEvidence);
    let early = reducer.observe(EPOCH + 1, program(41_500, ProgramReport::Working));
    assert_eq!(early.report.cause, Cause::NoEvidence);
    assert_eq!(
        reducer.begin_epoch(EPOCH + 1, at(44_000)).void_tickets,
        None
    );
}
