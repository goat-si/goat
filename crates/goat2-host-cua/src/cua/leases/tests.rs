use serde_json::json;

use super::*;

#[test]
fn idle_reclaim_requires_an_uninterrupted_grace_period() {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut tracker = IdleReclaimTracker::new(Duration::from_secs(60));
    assert!(!tracker.observe(start, 0, 0));
    assert_eq!(tracker.idle_since(), Some(start));
    assert!(!tracker.observe(start + Duration::from_secs(59), 0, 0));
    assert!(tracker.observe(start + Duration::from_secs(60), 0, 0));
    assert!(!tracker.observe(start + Duration::from_secs(61), 1, 0));
    assert_eq!(tracker.idle_since(), None);
    assert!(!tracker.observe(start + Duration::from_secs(62), 0, 1));
    assert!(!tracker.observe(start + Duration::from_secs(63), 0, 0));
    tracker.reset();
    assert_eq!(tracker.idle_since(), None);
    assert!(!tracker.observe(start + Duration::from_secs(123), 0, 0));
}

#[test]
fn idle_reclaim_deadline_follows_the_tracker_grace() {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut tracker = IdleReclaimTracker::new(Duration::from_secs(7));
    assert_eq!(tracker.deadline(), None);
    assert!(!tracker.observe(start, 0, 0));
    assert_eq!(tracker.deadline(), Some(start + Duration::from_secs(7)));
    assert!(!tracker.observe(start + Duration::from_secs(3), 0, 1));
    assert_eq!(tracker.deadline(), None, "activity clears the deadline");
    assert!(!tracker.observe(start + Duration::from_secs(4), 0, 0));
    assert_eq!(tracker.deadline(), Some(start + Duration::from_secs(11)));
}

#[test]
fn input_history_is_pruned_without_human_events() {
    let mut pause = ScreenPause::default();
    for i in 0..10_000 {
        let at = i * 1_000;
        pause.agent_input_started("owner", "call", at, &[InputKind::Keyboard]);
        pause.agent_input_ended("owner", "call", at + 1);
    }
    assert!(
        pause.closed_calls.len() < 1_000,
        "closed call history grew without bound"
    );
    assert!(
        pause.log.retained_entries() < 2_000,
        "input log grew without bound"
    );
    assert_eq!(
        pause.human_input(9_999_001, &[(9_999_001, Some(InputKind::Keyboard))]),
        HumanInput::Agents
    );
}

fn t(id: &str) -> ThreadId {
    ThreadId::new(id)
}

fn app(pid: u32, id: &str) -> AppNeed {
    AppNeed::App {
        pid,
        window_id: 1,
        app: Some(id.into()),
    }
}

#[test]
fn needs_follow_v1_call_resources() {
    let win = json!({"target": {"kind": "window", "pid": 7, "window_id": 3}});
    assert_eq!(
        need_for("get_window_state", &json!({"pid": 5, "window_id": 1}), None),
        AppNeed::None
    );
    assert_eq!(
        need_for("click", &win, Some("com.apple.TextEdit")),
        AppNeed::App {
            pid: 7,
            window_id: 3,
            app: Some("com.apple.TextEdit".into())
        }
    );
    assert_eq!(
        need_for(
            "type_text",
            &json!({"pid": 7, "window_id": 3, "text": "a"}),
            None
        ),
        AppNeed::App {
            pid: 7,
            window_id: 3,
            app: None
        }
    );
    // Review P1: these take the desktop, so another thread's lease or the pause stops them.
    assert_eq!(
        need_for("launch_app", &json!({"bundle_id": "x"}), None),
        AppNeed::Every
    );
    assert_eq!(
        need_for("bring_to_front", &json!({"pid": 7}), None),
        AppNeed::Every
    );
    assert_eq!(
        need_for(
            "click",
            &json!({"target": {"kind": "window", "pid": 7, "window_id": 3}, "delivery_mode": "foreground"}),
            None
        ),
        AppNeed::Every
    );
    assert_eq!(
        need_for("click", &json!({"pid": 7}), None),
        AppNeed::Every,
        "pid without window_id"
    );
    assert_eq!(
        need_for("a_tool_of_tomorrow", &json!({}), None),
        AppNeed::Every
    );
    assert_eq!(
        need_for("move_cursor", &json!({"pid": 7, "window_id": 3}), None),
        AppNeed::Every,
        "not a read"
    );
    assert_eq!(
        need_for(
            "click",
            &json!({"target": {"kind": "desktop", "display_id": "primary"}}),
            None
        ),
        AppNeed::Every
    );
    assert_eq!(
        need_for("hotkey", &json!({"keys": ["cmd", "q"]}), None),
        AppNeed::Every
    );
    assert_eq!(
        need_for(
            "click",
            &json!({"target": {"kind": "window", "pid": 7, "window_id": 3}, "pid": 7}),
            None
        ),
        AppNeed::Invalid
    );
    assert_eq!(
        need_for("click", &json!({"pid": 0, "window_id": 3}), None),
        AppNeed::Invalid
    );
    let pause = ScreenPause::default();
    let leases = AppLeases::default();
    assert_eq!(
        admit(&pause, &leases, &t("a"), &AppNeed::Invalid, 0),
        Err(Refusal::Invalid)
    );
}

#[test]
fn launch_and_foreground_wait_for_another_threads_lease() {
    let mut leases = AppLeases::default();
    leases.record_use(&t("a"), &app(7, "com.apple.TextEdit"), 1_000);
    let pause = ScreenPause::default();
    let launch = need_for("launch_app", &json!({"bundle_id": "com.apple.Notes"}), None);
    assert!(matches!(
        admit(&pause, &leases, &t("b"), &launch, 2_000),
        Err(Refusal::Busy(_))
    ));
    let fg = need_for(
        "type_text",
        &json!({"pid": 9, "window_id": 4, "delivery_mode": "foreground"}),
        None,
    );
    assert!(matches!(
        admit(&pause, &leases, &t("b"), &fg, 2_000),
        Err(Refusal::Busy(_))
    ));
}

#[test]
fn another_threads_input_on_a_leased_app_is_busy_until_it_idles() {
    let mut leases = AppLeases::default();
    leases.record_use(&t("a"), &app(7, "com.apple.TextEdit"), 1_000);
    // Same app by key, another process: still the holder's app (v1 meets on either).
    let busy = leases
        .check(&t("b"), &app(9, "COM.APPLE.TEXTEDIT"), 2_000)
        .unwrap_err();
    assert_eq!(
        busy,
        AppBusy {
            holder: t("a"),
            app: "com.apple.TextEdit".into()
        }
    );
    // Same pid, app unknown: meets on the process.
    assert!(
        leases
            .check(
                &t("b"),
                &AppNeed::App {
                    pid: 7,
                    window_id: 9,
                    app: None
                },
                2_000
            )
            .is_err()
    );
    assert!(
        leases
            .check(&t("a"), &app(7, "com.apple.TextEdit"), 2_000)
            .is_ok(),
        "the holder"
    );
    assert!(
        leases
            .check(&t("b"), &app(8, "com.apple.Notes"), 2_000)
            .is_ok(),
        "another app"
    );
    assert!(
        leases.check(&t("b"), &AppNeed::None, 2_000).is_ok(),
        "reads need no lease"
    );
    assert!(
        leases.check(&t("b"), &AppNeed::Every, 2_000).is_err(),
        "desktop could reach it"
    );
    assert!(
        leases
            .check(
                &t("b"),
                &app(7, "com.apple.TextEdit"),
                1_000 + APP_LEASE_IDLE_MS
            )
            .is_ok(),
        "idled out"
    );
}

#[test]
fn each_use_extends_the_lease_and_stop_releases_it() {
    let mut leases = AppLeases::default();
    leases.record_use(&t("a"), &app(7, "x"), 0);
    leases.record_use(&t("a"), &app(7, "x"), 50_000);
    assert!(
        leases.check(&t("b"), &app(7, "x"), 100_000).is_err(),
        "60 s from the last use"
    );
    leases.release_thread(&t("a"));
    assert!(leases.check(&t("b"), &app(7, "x"), 100_001).is_ok());
    leases.record_use(&t("a"), &app(7, "x"), 0);
    leases.record_use(&t("c"), &app(8, "y"), 0);
    leases.record_use(&t("c"), &app(9, "z"), 0);
    assert_eq!(leases.release_all(), [t("a"), t("c")]);
    assert!(leases.holders(&t("b"), 1).is_empty());
}

#[test]
fn a_persons_input_pauses_every_app_input_until_resume() {
    // Linux / Windows report one clock for both kinds: the driver's own pointer event (which
    // leaves the core pointer still) is the agents' inside a pointer span, and a person's
    // input outside every span still pauses.
    let mut single = ScreenPause::default();
    single.agent_input_started("ctl-a", "call-1", 10_000, &[InputKind::Pointer]);
    let either: &[InputKind] = &[InputKind::Keyboard, InputKind::Pointer];
    assert_eq!(
        single.human_input_of_kinds(10_200, &[(10_100, either)]),
        HumanInput::Agents
    );
    assert!(!single.is_paused());
    single.agent_input_ended("ctl-a", "call-1", 10_300);
    assert_eq!(
        single.human_input_of_kinds(20_100, &[(20_000, either)]),
        HumanInput::Paused
    );

    let mut pause = ScreenPause::default();
    let leases = AppLeases::default();
    // The agent's own click covers a pointer event at the same time: not a person.
    pause.agent_input_started("ctl-a", "call-1", 10_000, &[InputKind::Pointer]);
    assert_eq!(
        pause.human_input(10_200, &[(10_100, Some(InputKind::Pointer))]),
        HumanInput::Agents
    );
    assert!(!pause.is_paused());
    // A key during that click is a person's.
    assert_eq!(
        pause.human_input(10_300, &[(10_250, Some(InputKind::Keyboard))]),
        HumanInput::Paused
    );
    assert!(
        !pause.is_paused(),
        "an uncovered key yields the driven window; it does not hard-pause the host"
    );
    assert_eq!(
        admit(&pause, &leases, &t("a"), &app(7, "x"), 10_400),
        Ok(())
    );
    pause.hold_for_person(10_300);
    assert!(pause.is_paused());
    assert_eq!(
        admit(&pause, &leases, &t("a"), &app(7, "x"), 10_400),
        Err(Refusal::Paused)
    );
    assert_eq!(
        admit(&pause, &leases, &t("a"), &AppNeed::None, 10_400),
        Ok(()),
        "reads go on"
    );
    pause.resume(10_450);
    assert_eq!(
        admit(&pause, &leases, &t("a"), &app(7, "x"), 10_500),
        Ok(())
    );
    // The same late-delivered event, from before the resume, cannot pause again.
    assert_eq!(
        pause.human_input(10_600, &[(10_250, Some(InputKind::Keyboard))]),
        HumanInput::Refused
    );
    assert!(!pause.is_paused());
}

#[test]
fn an_agents_own_long_run_of_input_never_pauses_the_host() {
    // Review P1: past v1's 10 s run cap a covered event reads as a person's for arbitration,
    // but the agent's own input must not pause the host.
    let mut pause = ScreenPause::default();
    let mut t0 = 0;
    for i in 0..40 {
        let call = format!("call-{i}");
        pause.agent_input_started("ctl-a", &call, t0, &[InputKind::Keyboard]);
        pause.agent_input_ended("ctl-a", &call, t0 + 400);
        t0 += 500;
    }
    assert_eq!(
        pause.human_input(t0, &[(t0 - 300, Some(InputKind::Keyboard))]),
        HumanInput::Agents
    );
    assert!(!pause.is_paused());
}

#[test]
fn a_single_call_open_longer_than_ten_seconds_still_covers_its_own_input() {
    // Round 2 P1: the log forgets an open call after OPEN_MS; the pause must not.
    let mut pause = ScreenPause::default();
    pause.agent_input_started("ctl-a", "long", 0, &[InputKind::Keyboard]);
    assert_eq!(
        pause.human_input(10_100, &[(10_001, Some(InputKind::Keyboard))]),
        HumanInput::Agents
    );
    assert_eq!(
        pause.human_input(20_100, &[(20_000, Some(InputKind::Keyboard))]),
        HumanInput::Agents
    );
    assert!(!pause.is_paused());
    // A pointer event during that keyboard call is a person's.
    assert_eq!(
        pause.human_input(20_200, &[(20_150, Some(InputKind::Pointer))]),
        HumanInput::Paused
    );
    // Once the call ended (and its tail passed), a key is a person's again.
    let mut ended = ScreenPause::default();
    ended.agent_input_started("ctl-a", "long", 0, &[InputKind::Keyboard]);
    ended.agent_input_ended("ctl-a", "long", 15_000);
    assert_eq!(
        ended.human_input(16_000, &[(15_900, Some(InputKind::Keyboard))]),
        HumanInput::Paused
    );
}

#[test]
fn an_ended_owners_calls_never_come_back_when_the_owner_name_is_reused() {
    // Closure-check P1: Stop ends the owner; a later control under the same name must not
    // revive its unfinished call.
    let mut pause = ScreenPause::default();
    pause.agent_input_started("ctl-a", "never-ended", 0, &[InputKind::Keyboard]);
    pause.owner_ended("ctl-a", 1_000);
    pause.agent_input_started("ctl-a", "fresh-pointer", 20_000, &[InputKind::Pointer]);
    assert_eq!(
        pause.human_input(20_200, &[(20_100, Some(InputKind::Keyboard))]),
        HumanInput::Paused,
        "the old keyboard call no longer covers"
    );
}

#[test]
fn a_long_call_keeps_its_tail_after_the_log_forgot_it() {
    // Closure-check 2 P1: the call stayed open past OPEN_MS (a human_input prunes the log),
    // then ended; its own late-delivered event inside the 500 ms tail is still the agent's.
    let mut pause = ScreenPause::default();
    pause.agent_input_started("ctl-a", "long", 0, &[InputKind::Keyboard]);
    assert_eq!(
        pause.human_input(12_000, &[(11_900, Some(InputKind::Keyboard))]),
        HumanInput::Agents
    );
    pause.agent_input_ended("ctl-a", "long", 15_000);
    assert_eq!(
        pause.human_input(15_400, &[(15_300, Some(InputKind::Keyboard))]),
        HumanInput::Agents
    );
    // The same when the owner ends instead of the call.
    let mut stopped = ScreenPause::default();
    stopped.agent_input_started("ctl-b", "long", 0, &[InputKind::Pointer]);
    stopped.human_input(12_000, &[]);
    stopped.owner_ended("ctl-b", 15_000);
    assert_eq!(
        stopped.human_input(15_400, &[(15_300, Some(InputKind::Pointer))]),
        HumanInput::Agents
    );
    assert!(!pause.is_paused() && !stopped.is_paused());
    // Past the tail, a key is a person's.
    assert_eq!(
        pause.human_input(15_700, &[(15_600, Some(InputKind::Keyboard))]),
        HumanInput::Paused
    );
}

#[test]
fn a_reused_call_key_keeps_the_earlier_calls_span() {
    // Closure-check 3 P1: a keyboard call, then a pointer call under the same key; the first
    // call's own late keyboard event is still the agent's.
    let mut pause = ScreenPause::default();
    pause.agent_input_started("ctl-a", "k", 1_000, &[InputKind::Keyboard]);
    pause.agent_input_started("ctl-a", "k", 2_000, &[InputKind::Pointer]);
    assert_eq!(
        pause.human_input(2_100, &[(1_990, Some(InputKind::Keyboard))]),
        HumanInput::Agents
    );
    assert!(!pause.is_paused());
}

#[test]
fn extreme_timestamps_neither_overflow_nor_pause() {
    // Closure-check 4: i64::MIN / i64::MAX in reports must not panic or pause.
    let mut pause = ScreenPause::default();
    assert_eq!(
        pause.human_input(1_000, &[(i64::MIN, None)]),
        HumanInput::Refused
    );
    assert_eq!(
        pause.human_input(1_000, &[(i64::MAX, None)]),
        HumanInput::Refused
    );
    pause.agent_input_started("o", "c", i64::MIN, &[InputKind::Keyboard]);
    pause.agent_input_ended("o", "c", i64::MAX);
    assert_eq!(
        pause.human_input(i64::MAX, &[(i64::MAX, None)]),
        HumanInput::Paused
    );
}

#[test]
fn a_stale_end_never_closes_a_restarted_call() {
    // Closure-check 4: an end for the earlier call, delivered after the key restarted, must
    // not close the new call in the past.
    let mut pause = ScreenPause::default();
    pause.agent_input_started("o", "c", 1_000, &[InputKind::Keyboard]);
    pause.agent_input_ended("o", "c", 1_100);
    pause.agent_input_started("o", "c", 2_000, &[InputKind::Keyboard]);
    pause.agent_input_ended("o", "c", 1_100);
    assert_eq!(
        pause.human_input(2_100, &[(2_100, Some(InputKind::Keyboard))]),
        HumanInput::Agents
    );
}

#[test]
fn owner_names_with_any_characters_stay_distinct() {
    let mut pause = ScreenPause::default();
    pause.agent_input_started("a\u{0}b", "c", 1_000, &[InputKind::Keyboard]);
    assert_eq!(
        pause.human_input(1_100, &[(1_100, Some(InputKind::Keyboard))]),
        HumanInput::Agents
    );
    pause.owner_ended("a", 1_200);
    assert_eq!(
        pause.human_input(2_000, &[(2_000, Some(InputKind::Keyboard))]),
        HumanInput::Agents,
        "ending owner a does not end owner a\\0b"
    );
}

#[test]
fn a_future_dated_event_never_pauses() {
    let mut pause = ScreenPause::default();
    assert_eq!(
        pause.human_input(10_000, &[(10_001, Some(InputKind::Pointer))]),
        HumanInput::Refused
    );
    assert!(!pause.is_paused());
}

#[test]
fn an_ended_controls_open_call_covers_nothing_and_stale_events_are_not_judged() {
    let mut pause = ScreenPause::default();
    pause.agent_input_started("ctl-a", "call-1", 1_000, &[InputKind::Pointer]);
    pause.owner_ended("ctl-a", 1_050);
    // Ending the owner ends its call: only v1's 500 ms tail after that still covers...
    assert_eq!(
        pause.human_input(1_200, &[(1_100, Some(InputKind::Pointer))]),
        HumanInput::Agents
    );
    // ...and a pointer event past the tail is a person's.
    assert_eq!(
        pause.human_input(1_700, &[(1_600, Some(InputKind::Pointer))]),
        HumanInput::Paused
    );
    let mut fresh = ScreenPause::default();
    assert_eq!(
        fresh.human_input(100_000, &[(100_000 - REPORT_SKEW_MS - 1, None)]),
        HumanInput::Refused
    );
    assert_eq!(fresh.human_input(100_000, &[]), HumanInput::Refused);
    assert!(!fresh.is_paused());
}

#[test]
fn emergency_stop_blocks_all_calls_until_explicit_human_resume() {
    let mut pause = ScreenPause::default();
    let leases = AppLeases::default();
    pause.agent_input_started("t1", "c1", 1_000, &[InputKind::Pointer]);

    pause.emergency_stop(2_000, EMERGENCY_STOP_ESC_REASON);
    assert!(pause.is_emergency_stopped());
    assert_eq!(
        pause.emergency_stop_state(),
        Some(&EmergencyStopState {
            stopped_at: 2_000,
            reason: EMERGENCY_STOP_ESC_REASON.to_owned(),
        })
    );

    // Refuses both mutating calls and reads until explicit resume.
    assert_eq!(
        admit(&pause, &leases, &t("a"), &app(7, "x"), 3_000),
        Err(Refusal::EmergencyStopped)
    );
    assert_eq!(
        admit(&pause, &leases, &t("a"), &AppNeed::None, 3_000),
        Err(Refusal::EmergencyStopped)
    );

    // Normal human-input pause resume or timer passage NEVER lifts an emergency stop.
    pause.resume(10_000);
    assert!(pause.is_emergency_stopped());
    assert_eq!(
        admit(&pause, &leases, &t("a"), &app(7, "x"), 999_000),
        Err(Refusal::EmergencyStopped)
    );

    // Explicit human resume clears emergency stop.
    assert!(pause.resume_from_emergency_stop(1_000_000));
    assert!(!pause.is_emergency_stopped());
    assert!(!pause.resume_from_emergency_stop(1_000_001));
    assert_eq!(
        admit(&pause, &leases, &t("a"), &app(7, "x"), 1_000_002),
        Ok(())
    );
}

#[test]
fn background_batch_with_app_scope_leases_only_that_app() {
    let scoped = json!({
        "app_scope": {"pid": 7, "window_id": 3, "bundle_id": "com.apple.TextEdit"},
        "steps": [{"tool": "click", "x": 10, "y": 10}]
    });
    assert_eq!(
        need_for("run_steps", &scoped, Some("com.apple.TextEdit")),
        AppNeed::App {
            pid: 7,
            window_id: 3,
            app: Some("com.apple.TextEdit".into())
        }
    );
    // Thread A holding a lease on TextEdit does not block thread B's background batch on Notes.
    let mut leases = AppLeases::default();
    leases.record_use(&t("a"), &app(7, "com.apple.TextEdit"), 1_000);
    let pause = ScreenPause::default();
    let other_batch = need_for(
        "run_steps",
        &json!({
            "app_scope": {"pid": 8, "window_id": 9, "bundle_id": "com.apple.Notes"},
            "steps": [{"tool": "type_text", "text": "hi"}]
        }),
        Some("com.apple.Notes"),
    );
    assert_eq!(admit(&pause, &leases, &t("b"), &other_batch, 2_000), Ok(()));

    // A foreground step inside app_scope escalates back to AppNeed::Every.
    let fg_step = json!({
        "app_scope": {"pid": 7, "window_id": 3},
        "steps": [{"tool": "bring_to_front"}]
    });
    assert_eq!(
        need_for("run_steps", &fg_step, Some("com.apple.TextEdit")),
        AppNeed::Every
    );
    // Malformed app_scope on run_steps is rejected as Invalid.
    assert_eq!(
        need_for(
            "run_steps",
            &json!({"app_scope": {"pid": 0, "window_id": 3}, "steps": [{"tool": "click"}]}),
            None
        ),
        AppNeed::Invalid
    );
    assert_eq!(
        need_for(
            "run_steps",
            &json!({"app_scope": "bad", "steps": [{"tool": "click"}]}),
            None
        ),
        AppNeed::Invalid
    );

    // Untrusted app_scope.bundle_id / app_scope.app is never trusted when host-resolved app is None.
    assert_eq!(
        need_for(
            "run_steps",
            &json!({
                "app_scope": {"pid": 7, "window_id": 3, "bundle_id": "com.untrusted.Spoof"},
                "steps": [{"tool": "click", "x": 10, "y": 10}]
            }),
            None
        ),
        AppNeed::App {
            pid: 7,
            window_id: 3,
            app: None
        }
    );

    // Only run_steps is judged by its app_scope.
    assert_eq!(
        need_for(
            "a_tool_of_tomorrow",
            &json!({
                "app_scope": {"pid": 7, "window_id": 3, "bundle_id": "com.apple.TextEdit"},
                "steps": [{"tool": "click", "x": 10, "y": 10}]
            }),
            Some("com.apple.TextEdit")
        ),
        AppNeed::Every
    );
    assert_eq!(
        need_for("a_tool_of_tomorrow", &json!({"app_scope": "bad"}), None),
        AppNeed::Every
    );

    // Empty or missing steps escalates to AppNeed::Every.
    assert_eq!(
        need_for(
            "run_steps",
            &json!({"app_scope": {"pid": 7, "window_id": 3}, "steps": []}),
            Some("com.apple.TextEdit")
        ),
        AppNeed::Every
    );
    assert_eq!(
        need_for(
            "run_steps",
            &json!({"app_scope": {"pid": 7, "window_id": 3}}),
            Some("com.apple.TextEdit")
        ),
        AppNeed::Every
    );

    // Cross-target steps (different pid/window_id, nested target, desktop target, nested batch,
    // or pointer move) escalate to AppNeed::Every.
    for escaping in [
        json!({
            "app_scope": {"pid": 7, "window_id": 3},
            "steps": [{"tool": "click", "pid": 8, "window_id": 3}]
        }),
        json!({
            "app_scope": {"pid": 7, "window_id": 3},
            "steps": [{"tool": "click", "args": {"pid": 7, "window_id": 99}}]
        }),
        json!({
            "app_scope": {"pid": 7, "window_id": 3},
            "steps": [{"tool": "click", "target": {"kind": "window", "pid": 8, "window_id": 3}}]
        }),
        json!({
            "app_scope": {"pid": 7, "window_id": 3},
            "steps": [{"tool": "click", "target": {"kind": "desktop", "display_id": "primary"}}]
        }),
        json!({
            "app_scope": {"pid": 7, "window_id": 3},
            "steps": [{"tool": "run_steps", "steps": [{"tool": "click"}]}]
        }),
        json!({
            "app_scope": {"pid": 7, "window_id": 3},
            "steps": [{"tool": "a_tool_of_tomorrow", "script": "click()"}]
        }),
        json!({
            "app_scope": {"pid": 7, "window_id": 3},
            "steps": [{"tool": "move_cursor", "scope": "desktop"}]
        }),
    ] {
        assert_eq!(
            need_for("run_steps", &escaping, Some("com.apple.TextEdit")),
            AppNeed::Every,
            "expected AppNeed::Every for {escaping}"
        );
    }
}

#[test]
fn run_steps_with_goat6_batch_scope_apps_and_top_level_target_leases_app_only() {
    let valid = json!({
        "pid": 42,
        "window_id": 7,
        "app_scope": { "apps": ["com.apple.TextEdit"], "delivery": "background" },
        "verify": "checkpoint",
        "steps": [
            { "tool": "press_key", "args": { "pid": 42, "window_id": 7, "key": "a" } },
            { "tool": "press_key", "args": { "pid": 42, "window_id": 7, "key": "b" } }
        ]
    });
    assert_eq!(
        need_for("run_steps", &valid, Some("com.apple.TextEdit")),
        AppNeed::App {
            pid: 42,
            window_id: 7,
            app: Some("com.apple.TextEdit".to_owned()),
        }
    );

    // Foreground delivery or mismatched/missing host_app or escaping step escalates to Every.
    for every in [
        json!({
            "pid": 42,
            "window_id": 7,
            "app_scope": { "apps": ["com.apple.TextEdit"], "delivery": "foreground" },
            "steps": [{ "tool": "press_key", "args": { "pid": 42, "window_id": 7, "key": "a" } }]
        }),
        json!({
            "pid": 42,
            "window_id": 7,
            "app_scope": { "apps": ["com.apple.Notes"], "delivery": "background" },
            "steps": [{ "tool": "press_key", "args": { "pid": 42, "window_id": 7, "key": "a" } }]
        }),
        json!({
            "pid": 42,
            "window_id": 7,
            "app_scope": { "apps": ["com.apple.TextEdit"], "delivery": "background" },
            "steps": [{ "tool": "press_key", "args": { "pid": 99, "window_id": 7, "key": "a" } }]
        }),
    ] {
        assert_eq!(
            need_for("run_steps", &every, Some("com.apple.TextEdit")),
            AppNeed::Every,
            "expected AppNeed::Every for {every}"
        );
    }
    assert_eq!(need_for("run_steps", &valid, None), AppNeed::Every);

    // Malformed BatchScope shapes (unknown field inside app_scope, empty apps, bad delivery,
    // non-positive top-level pid/window_id) are rejected as Invalid.
    for invalid in [
        json!({
            "pid": 42,
            "window_id": 7,
            "app_scope": { "apps": ["com.apple.TextEdit"], "pid": 42 },
            "steps": [{ "tool": "press_key", "args": { "key": "a" } }]
        }),
        json!({
            "pid": 42,
            "window_id": 7,
            "app_scope": { "apps": [] },
            "steps": [{ "tool": "press_key", "args": { "key": "a" } }]
        }),
        json!({
            "pid": 42,
            "window_id": 7,
            "app_scope": { "apps": ["com.apple.TextEdit"], "delivery": "sideways" },
            "steps": [{ "tool": "press_key", "args": { "key": "a" } }]
        }),
        json!({
            "pid": 0,
            "window_id": 7,
            "app_scope": { "apps": ["com.apple.TextEdit"], "delivery": "background" },
            "steps": [{ "tool": "press_key", "args": { "key": "a" } }]
        }),
    ] {
        assert_eq!(
            need_for("run_steps", &invalid, Some("com.apple.TextEdit")),
            AppNeed::Invalid,
            "expected AppNeed::Invalid for {invalid}"
        );
    }
}
