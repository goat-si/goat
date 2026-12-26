//! Queue selection and mutation policy tests.

use super::*;

fn input(id: &str, mode: InputMode, is_child: bool) -> QueuedInput {
    QueuedInput {
        input_id: InputId::new(id),
        text: id.into(),
        mode,
        source: if is_child {
            InputSource::Child {
                thread_id: ThreadId::new(id),
            }
        } else {
            InputSource::User
        },
        attachments: vec![],
        context_records: vec![],
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        model_override: None,
        quoted_message: None,
    }
}
fn ids(items: &[QueuedInput]) -> Vec<InputId> {
    items.iter().map(|q| q.input_id.clone()).collect()
}
fn coding(pending: &[QueuedInput]) -> Vec<QueuedInput> {
    take_batch(pending, false)
}
fn bot(pending: &[QueuedInput]) -> Vec<QueuedInput> {
    take_batch(pending, true)
}
fn routine(id: &str) -> QueuedInput {
    QueuedInput {
        source: InputSource::System,
        ..input(id, InputMode::Followup, false)
    }
}
fn agent_send(id: &str) -> QueuedInput {
    QueuedInput {
        created_by: Some(goat2_contracts::Actor::Agent),
        sender_thread_id: Some(ThreadId::new("thr_agent")),
        ..input(id, InputMode::Followup, false)
    }
}

/// Drains the queue the way the actor does: one batch per run, in order.
fn runs(
    mut pending: Vec<QueuedInput>,
    take: fn(&[QueuedInput]) -> Vec<QueuedInput>,
) -> Vec<Vec<InputId>> {
    let mut out = Vec::new();
    while !pending.is_empty() {
        let batch = take(&pending);
        assert!(!batch.is_empty());
        pending.retain(|q| !batch.iter().any(|b| b.input_id == q.input_id));
        out.push(ids(&batch));
    }
    out
}

/// PRD bot redesign 4.1 #3: on a bot thread the person's message goes before queued child
/// reports, and child reports before routines, each tier in arrival order.
#[test]
fn a_bot_answers_the_person_before_child_reports_and_routines() {
    let r1 = routine("r1");
    let c1 = input("c1", InputMode::Followup, true);
    let p1 = input("p1", InputMode::Followup, false);
    let r2 = routine("r2");
    let c2 = input("c2", InputMode::Followup, true);
    let p2 = input("p2", InputMode::Followup, false);
    let queue = vec![
        r1.clone(),
        c1.clone(),
        p1.clone(),
        r2.clone(),
        c2.clone(),
        p2.clone(),
    ];
    assert_eq!(
        runs(queue.clone(), bot),
        vec![
            vec![p1.input_id.clone()],
            vec![p2.input_id.clone()],
            ids(&[c1.clone(), c2.clone()]),
            vec![r1.input_id.clone()],
            vec![r2.input_id.clone()],
        ]
    );
    // A coding thread keeps its order: every child report first, then arrival order.
    assert_eq!(
        runs(queue, coding),
        vec![
            ids(&[c1, c2]),
            ids(&[r1]),
            ids(&[p1]),
            ids(&[r2]),
            ids(&[p2]),
        ]
    );
}

#[test]
fn a_bot_still_takes_an_interrupt_first_and_keeps_the_persons_collect_run() {
    let c = input("c", InputMode::Followup, true);
    let interrupt = input("i", InputMode::Interrupt, false);
    assert_eq!(
        ids(&bot(&[
            c.clone(),
            input("p", InputMode::Followup, false),
            interrupt.clone()
        ])),
        ids(&[interrupt])
    );
    let a = input("a", InputMode::Collect, false);
    let b = input("b", InputMode::Collect, false);
    let tail = input("tail", InputMode::Followup, false);
    assert_eq!(
        ids(&bot(&[routine("r"), c, a.clone(), b.clone(), tail])),
        ids(&[a, b])
    );
    assert!(bot(&[]).is_empty());
}

/// An agent's send to a bot thread (source user, created by an agent) is not the person: it
/// waits behind child reports like a routine.
#[test]
fn an_agents_send_to_a_bot_is_not_the_persons_message() {
    let c = input("c", InputMode::Followup, true);
    let sent = agent_send("agent");
    assert_eq!(ids(&bot(&[sent.clone(), c.clone()])), ids(&[c]));
    let r = routine("r");
    assert_eq!(ids(&bot(&[r.clone(), sent.clone()])), ids(&[r]));
    assert_eq!(ids(&bot(std::slice::from_ref(&sent))), ids(&[sent]));
}

fn ready() -> PromoteState {
    PromoteState {
        continuation: false,
        running: true,
        stopping: false,
        resend_blocked: false,
        steerable: true,
        turn_ready: true,
    }
}

#[test]
fn compact_and_continuation_boundaries_split_collect_runs_without_losing_order() {
    fn split(batch: Vec<QueuedInput>) -> Vec<QueuedInput> {
        split_control_boundaries(batch, &[])
    }
    let a = input("a", InputMode::Collect, false);
    let compact = input("/compact", InputMode::Collect, false);
    let b = input("b", InputMode::Collect, false);
    assert_eq!(
        ids(&split(vec![a.clone(), compact.clone(), b.clone()])),
        ids(std::slice::from_ref(&a))
    );
    assert_eq!(
        ids(&split(vec![compact.clone(), b.clone()])),
        ids(&[compact])
    );
    assert_eq!(
        ids(&split(vec![a.clone(), b.clone()])),
        ids(&[a.clone(), b.clone()])
    );
    let after = input("after", InputMode::Collect, false);
    // A leading space, upper case, arguments and a context record keep it a control.
    let spaced = input(" /COMPACT notes", InputMode::Collect, false);
    assert_eq!(
        ids(&split(vec![spaced.clone(), after.clone()])),
        ids(std::slice::from_ref(&spaced))
    );
    let mut structured = spaced;
    structured.context_records.push(app_record());
    assert_eq!(
        ids(&split(vec![structured.clone(), after.clone()])),
        ids(&[structured])
    );
    // A word that only starts like a control is a prompt.
    let word = input("/compacted", InputMode::Collect, false);
    assert_eq!(
        ids(&split(vec![word.clone(), after.clone()])),
        ids(&[word, after])
    );
    // An engine continuation: first, it runs alone; later, the batch stops before it.
    let cont = input("cont", InputMode::Collect, false);
    let continuations = [cont.input_id.clone()];
    assert_eq!(
        ids(&split_control_boundaries(
            vec![a.clone(), cont.clone(), b.clone()],
            &continuations
        )),
        ids(&[a])
    );
    assert_eq!(
        ids(&split_control_boundaries(
            vec![cont.clone(), b],
            &continuations
        )),
        ids(&[cont])
    );
}

fn with_text(id: &str, text: &str, mode: InputMode) -> QueuedInput {
    QueuedInput {
        text: text.into(),
        ..input(id, mode, false)
    }
}

fn app_record() -> goat2_contracts::ComposerContextRecord {
    goat2_contracts::ComposerContextRecord::App {
        mention_id: "m".into(),
        app_bundle_id: "test.app".into(),
        name: None,
    }
}

/// F23: `/goal` and `/compact` always take a turn of their own, also inside a collect run and
/// also when they carry a context record, so the engine sees them as the only input.
#[test]
fn goal_and_compact_controls_always_run_on_their_own_turn() {
    let a = input("a", InputMode::Collect, false);
    let goal = with_text("goal", "/goal ship the release", InputMode::Collect);
    let b = input("b", InputMode::Collect, false);
    assert_eq!(
        ids(&split_control_boundaries(
            vec![a.clone(), goal.clone(), b.clone()],
            &[]
        )),
        ids(std::slice::from_ref(&a))
    );
    assert_eq!(
        ids(&split_control_boundaries(
            vec![goal.clone(), b.clone()],
            &[]
        )),
        ids(std::slice::from_ref(&goal))
    );
    let mut compact = with_text("compact", "/compact", InputMode::Collect);
    compact.context_records.push(app_record());
    assert_eq!(
        ids(&split_control_boundaries(
            vec![a.clone(), compact.clone(), b.clone()],
            &[]
        )),
        ids(std::slice::from_ref(&a))
    );
    assert_eq!(
        ids(&split_control_boundaries(vec![compact.clone(), b], &[])),
        ids(&[compact])
    );
}

/// A person's queued follow-ups share one run, each kept as its own input, up to 8 inputs or
/// 32 KiB of text (the first one always goes).
#[test]
fn a_persons_queued_followups_share_a_run_up_to_eight_inputs_or_32_kib() {
    let many: Vec<_> = (0..10)
        .map(|i| input(&format!("f{i}"), InputMode::Followup, false))
        .collect();
    assert_eq!(
        runs(many.clone(), coding),
        vec![ids(&many[..8]), ids(&many[8..])]
    );
    let big = |id: &str| with_text(id, &"x".repeat(12 * 1024), InputMode::Followup);
    let (b1, b2, b3) = (big("b1"), big("b2"), big("b3"));
    assert_eq!(
        runs(vec![b1.clone(), b2.clone(), b3.clone()], coding),
        vec![ids(&[b1, b2]), ids(&[b3])]
    );
    let huge = with_text("huge", &"y".repeat(40 * 1024), InputMode::Followup);
    let next = input("next", InputMode::Followup, false);
    assert_eq!(
        runs(vec![huge.clone(), next.clone()], coding),
        vec![ids(&[huge]), ids(&[next])]
    );
    // Every input keeps its own id, attachments and context records.
    let plain = input("plain", InputMode::Followup, false);
    let mut noted = input("noted", InputMode::Followup, false);
    noted.context_records.push(app_record());
    let batch = coding(&[plain.clone(), noted.clone()]);
    assert_eq!(batch, vec![plain, noted]);
}

/// Only the same person's plain follow-ups that sit next to each other in the queue coalesce.
#[test]
fn only_adjacent_plain_followups_of_the_same_person_coalesce() {
    let f1 = input("f1", InputMode::Followup, false);
    let f2 = input("f2", InputMode::Followup, false);
    let model_override = QueuedInput {
        model_override: Some(Box::new(goat2_contracts::ReplyModelOverride {
            selection: goat2_contracts::ModelSelection {
                instance_id: "other-instance".into(),
                model: "other".into(),
                options: None,
            },
            consent: None,
        })),
        ..input("override", InputMode::Followup, false)
    };
    let retry = input("retry:run_1:in_1", InputMode::Followup, false);
    let resume = input("persist:resume_1", InputMode::Followup, false);
    let goal = with_text("goal", "/goal finish", InputMode::Followup);
    let steer = input("steer", InputMode::Steer, false);
    let collect = input("collect", InputMode::Collect, false);
    for other in [
        agent_send("agent"),
        routine("routine"),
        model_override,
        retry,
        resume,
        goal,
        collect,
    ] {
        assert_eq!(
            ids(&coding(&[f1.clone(), other.clone(), f2.clone()])),
            ids(std::slice::from_ref(&f1)),
            "{:?} joined the person's run",
            other.input_id
        );
    }
    assert_eq!(ids(&coding(&[steer.clone(), f1.clone()])), ids(&[steer]));
    // On a bot thread the person goes first, but only neighbours in the real queue coalesce.
    let c = input("c", InputMode::Followup, true);
    let p3 = input("p3", InputMode::Followup, false);
    assert_eq!(
        runs(vec![f1.clone(), f2.clone(), c.clone(), p3.clone()], bot),
        vec![ids(&[f1, f2]), ids(&[p3]), ids(&[c])]
    );
}

fn rules(usage_limit_open: bool) -> BatchRules<'static> {
    BatchRules {
        bot: false,
        continuations: &[],
        usage_limit_open,
        archived: false,
        asked: &[],
    }
}

/// #7240: an archived thread runs only what a person wrote in it, whatever waits ahead of it.
#[test]
fn an_archived_thread_runs_only_what_a_person_wrote() {
    let archived = BatchRules {
        archived: true,
        ..rules(false)
    };
    let report = input("c", InputMode::Followup, true);
    let agent = agent_send("agent");
    let mine = input("p", InputMode::Followup, false);
    assert!(next_batch(&[report.clone(), agent.clone()], &archived).is_empty());
    assert_eq!(
        ids(&next_batch(&[report, agent, mine.clone()], &archived)),
        ids(&[mine])
    );
    // A retry the timer queued before the archive waits; one the person asked for runs.
    let retry = input("retry:run_1:in_1", InputMode::Followup, false);
    assert!(next_batch(std::slice::from_ref(&retry), &archived).is_empty());
    let asked = BatchRules {
        asked: std::slice::from_ref(&retry.input_id),
        ..archived
    };
    assert_eq!(
        ids(&next_batch(std::slice::from_ref(&retry), &asked)),
        ids(std::slice::from_ref(&retry))
    );
}

/// F24: under an open usage-limit hold only a person's own message may start, chosen from the
/// whole queue so a child's report or a host wake ahead of it does not block it; a retry, a
/// child's report and a host wake wait for the hold to resolve.
#[test]
fn an_open_usage_limit_lets_only_a_persons_message_start() {
    let c = input("c", InputMode::Followup, true);
    let r = routine("wake");
    let retry = input("retry:run_1:in_1", InputMode::Followup, false);
    let p1 = input("p1", InputMode::Followup, false);
    let p2 = input("p2", InputMode::Followup, false);
    assert!(next_batch(&[c.clone(), r.clone(), retry.clone()], &rules(true)).is_empty());
    assert!(next_batch(&[agent_send("agent")], &rules(true)).is_empty());
    assert_eq!(
        ids(&next_batch(
            &[c.clone(), p1.clone(), p2.clone()],
            &rules(true)
        )),
        ids(&[p1.clone(), p2.clone()])
    );
    assert_eq!(
        ids(&next_batch(
            &[r.clone(), p1.clone(), c.clone(), p2.clone()],
            &rules(true)
        )),
        ids(std::slice::from_ref(&p1))
    );
    // Without the hold the usual order holds: every child report first.
    assert_eq!(
        ids(&next_batch(
            &[c.clone(), p1.clone(), p2.clone()],
            &rules(false)
        )),
        ids(&[c])
    );
    // A person's interrupt still goes first; a person's /goal still runs alone.
    let interrupt = input("i", InputMode::Interrupt, false);
    assert_eq!(
        ids(&next_batch(
            &[r.clone(), p1.clone(), interrupt.clone()],
            &rules(true)
        )),
        ids(&[interrupt])
    );
    let goal = with_text("goal", "/goal x", InputMode::Followup);
    assert_eq!(
        ids(&next_batch(&[r, goal.clone(), p1], &rules(true))),
        ids(&[goal])
    );
}

/// F20: only a person's input or an agent's explicit send undoes a person's Stop.
#[test]
fn only_a_person_or_an_agents_explicit_send_releases_a_stop_hold() {
    let agent = Actor::Agent;
    fn release<'a>(source: &'a InputSource, created_by: Option<&'a Actor>) -> HoldRelease<'a> {
        HoldRelease {
            source,
            created_by,
            automatic: false,
            continuation: false,
            merge_back: false,
            answers_request: false,
        }
    }
    let system = InputSource::System;
    let user = InputSource::User;
    let child_source = InputSource::Child {
        thread_id: ThreadId::new("c"),
    };
    assert!(releases_stop_hold(release(&user, None)));
    assert!(releases_stop_hold(release(&system, Some(&agent))));
    // Host wakes: a background process or wait, a wait match, a routed decision, a routine.
    assert!(!releases_stop_hold(release(&system, None)));
    assert!(!releases_stop_hold(release(&child_source, None)));
    for blocked in [
        HoldRelease {
            automatic: true,
            ..release(&user, None)
        },
        HoldRelease {
            continuation: true,
            ..release(&system, Some(&agent))
        },
        HoldRelease {
            merge_back: true,
            ..release(&system, Some(&agent))
        },
        HoldRelease {
            answers_request: true,
            ..release(&system, Some(&agent))
        },
        HoldRelease {
            answers_request: true,
            ..release(&user, None)
        },
    ] {
        assert!(!releases_stop_hold(blocked));
    }
}

#[test]
fn routine_watch_progress_waits_for_a_persons_turn_but_failures_and_ends_do_not() {
    let comment =
        "Update on pull request #8 (u8), which GOAT is watching for you:\n- reviewer commented";
    let failed = "Update on pull request #7 (u7), which GOAT is watching for you:\n- Checks failed on abc1234:\n  - build";
    assert!(watch_update_waits_for_turn_end(
        "pr-watch:progress:wake_1",
        comment,
        true
    ));
    assert!(!watch_update_waits_for_turn_end(
        "pr-watch:progress:wake_1",
        comment,
        false
    ));
    assert!(!watch_update_waits_for_turn_end(
        "pr-watch:progress:wake_1",
        failed,
        true
    ));
    assert!(!watch_update_waits_for_turn_end(
        "pr-watch:terminal:wake_2",
        comment,
        true
    ));
    assert!(!watch_update_waits_for_turn_end(
        "background-wait:wake_3",
        comment,
        true
    ));
}

#[test]
fn batches_interrupts_then_all_children_or_contiguous_collect() {
    let h = input("h", InputMode::Collect, false);
    let c1 = input("c1", InputMode::Followup, true);
    let c2 = input("c2", InputMode::Collect, true);
    let h2 = input("h2", InputMode::Collect, false);
    assert_eq!(
        ids(&coding(&[h.clone(), c1.clone(), h2.clone(), c2.clone()])),
        ids(&[c1, c2])
    );
    let interrupt = input("i", InputMode::Interrupt, false);
    assert_eq!(
        ids(&coding(&[h.clone(), interrupt.clone()])),
        ids(&[interrupt])
    );
    let c = input("child", InputMode::Followup, true);
    let interrupt = input("interrupt", InputMode::Interrupt, false);
    assert_eq!(ids(&coding(&[c, interrupt.clone()])), ids(&[interrupt]));
    assert_eq!(
        ids(&coding(&[
            h.clone(),
            h2.clone(),
            input("end", InputMode::Followup, false)
        ])),
        ids(&[h, h2])
    );
    assert!(coding(&[]).is_empty());
    let first = input("first", InputMode::Followup, false);
    assert_eq!(
        ids(&coding(&[
            first.clone(),
            input("second", InputMode::Collect, false)
        ])),
        ids(&[first])
    );
    // Usage-limit retry followups for the same originating run batch into one run without
    // absorbing unrelated later messages (even if an unrelated message arrived between partial
    // retry admissions across a crash).
    let r1 = input("retry:run_1:in_1", InputMode::Followup, false);
    let r2 = input("retry:run_1:in_2", InputMode::Followup, false);
    let after = input("after", InputMode::Followup, false);
    assert_eq!(
        ids(&coding(&[r1.clone(), r2.clone(), after.clone()])),
        ids(&[r1.clone(), r2.clone()])
    );
    assert_eq!(
        ids(&coding(&[r1.clone(), after.clone(), r2.clone()])),
        ids(&[r1, r2])
    );
}

#[test]
fn mutation_guards_blank_and_child_inputs() {
    let h = input("h", InputMode::Followup, false);
    let c = input("c", InputMode::Followup, true);
    assert_eq!(
        editable(&h, Some(" \n ")).unwrap_err().code,
        Reason::InvalidRequest
    );
    assert!(editable(&h, Some("hello")).is_ok());
    assert!(editable(&h, None).is_ok());
    assert!(editable(&c, Some("hello")).is_err());
    assert!(editable(&c, None).is_err());
}

#[test]
fn reorder_respects_child_priority_and_relative_order() {
    let a = input("a", InputMode::Followup, false);
    let b = input("b", InputMode::Followup, false);
    let c = input("c", InputMode::Followup, true);
    let d = input("d", InputMode::Followup, true);
    let queue = [c.clone(), d.clone(), a.clone(), b.clone()];
    assert!(reorder(&queue, &ids(&[c.clone(), d.clone(), b.clone(), a.clone()])).is_ok());
    assert!(reorder(&queue, &ids(&[d.clone(), c.clone(), a.clone(), b.clone()])).is_err());
    assert!(reorder(&queue, &ids(&[a.clone(), c.clone(), d.clone(), b.clone()])).is_err());
    // [h, c] -> [c, h] and [c, h] -> [h, c] are both refused (child wakes never move).
    assert!(reorder(&[a.clone(), c.clone()], &ids(&[c.clone(), a.clone()])).is_err());
    assert!(reorder(&[c.clone(), a.clone()], &ids(&[a.clone(), c.clone()])).is_err());
    // Legitimate human-only reorder [h1, h2, c] -> [h2, h1, c] (full or partial) is allowed.
    let arrived_before_child = [a.clone(), b.clone(), c.clone()];
    assert!(
        reorder(
            &arrived_before_child,
            &ids(&[b.clone(), a.clone(), c.clone()])
        )
        .is_ok()
    );
    assert!(reorder(&arrived_before_child, &ids(&[b.clone(), a.clone()])).is_ok());
    // Implicit moves of a child wake across human items (full or partial) are refused.
    let mixed = [a.clone(), c.clone(), b.clone()];
    assert!(reorder(&mixed, &ids(&[b.clone(), a.clone(), c.clone()])).is_err());
    assert!(reorder(&mixed, &ids(&[b.clone(), c.clone(), a.clone()])).is_err());
    assert!(reorder(&mixed, &ids(&[b.clone(), a.clone()])).is_err());
    assert!(reorder(&queue, &ids(&[b.clone(), a.clone()])).is_err());
    assert!(reorder(&[a.clone(), c.clone()], &ids(std::slice::from_ref(&c))).is_err());
    assert!(reorder(&[a.clone(), b.clone()], &ids(&[b, a])).is_ok());
}

#[test]
fn promotion_reports_starting_and_nonsteerable_with_precedence() {
    let h = input("h", InputMode::Followup, false);
    let starting = PromoteState {
        turn_ready: false,
        ..ready()
    };
    assert_eq!(
        promote(Some(&h), starting).unwrap_err().message,
        "the running turn is still starting; the message stays queued"
    );
    let unsupported = PromoteState {
        steerable: false,
        turn_ready: false,
        ..ready()
    };
    assert_eq!(
        promote(Some(&h), unsupported).unwrap_err().message,
        "the active engine session cannot be steered"
    );
}

#[test]
fn promotion_checks_every_admission_condition() {
    let h = input("h", InputMode::Followup, false);
    let c = input("c", InputMode::Followup, true);
    assert!(promote(Some(&h), ready()).is_ok());
    assert_eq!(promote(None, ready()).unwrap_err().code, Reason::NotQueued);
    assert_eq!(
        promote(Some(&c), ready()).unwrap_err().code,
        Reason::SteerRefused
    );
    let states = [
        PromoteState {
            continuation: true,
            ..ready()
        },
        PromoteState {
            running: false,
            ..ready()
        },
        PromoteState {
            stopping: true,
            ..ready()
        },
        PromoteState {
            resend_blocked: true,
            ..ready()
        },
        PromoteState {
            steerable: false,
            ..ready()
        },
        PromoteState {
            turn_ready: false,
            ..ready()
        },
    ];
    for state in states {
        assert_eq!(
            promote(Some(&h), state).unwrap_err().code,
            Reason::SteerRefused
        );
    }
}
