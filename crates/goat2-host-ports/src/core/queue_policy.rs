//! Queue selection and mutation policy.

use crate::api::Refusal;
use crate::api::commands::Reason;
use goat2_contracts::{InputId, InputMode, InputSource, QueuedInput};

fn child(q: &QueuedInput) -> bool {
    matches!(q.source, InputSource::Child { .. })
}

/// The inputs the next run carries. An interrupt goes first, alone; then every child's report
/// together; then the oldest input alone, or the collect run it starts.
///
/// A bot thread (`bot`) answers the person first (PRD bot redesign 4.1 #3, `user >
/// child.reported > routine`): after an interrupt, the person's oldest message (with the collect
/// run it starts among the person's messages) goes before child reports, and child reports go
/// before routines and other system wakes. Each tier keeps its arrival order. Other threads keep
/// the order above.
pub fn take_batch(pending: &[QueuedInput], bot: bool) -> Vec<QueuedInput> {
    if let Some(q) = pending.iter().find(|q| q.mode == InputMode::Interrupt) {
        return vec![q.clone()];
    }
    if bot {
        let people: Vec<_> = pending
            .iter()
            .filter(|q| q.source.is_human() && q.created_by != Some(goat2_contracts::Actor::Agent))
            .cloned()
            .collect();
        if !people.is_empty() {
            return oldest_batch(&people);
        }
    }
    let children: Vec<_> = pending.iter().filter(|q| child(q)).cloned().collect();
    if !children.is_empty() {
        return children;
    }
    oldest_batch(pending)
}

/// The oldest input alone, every retry input belonging to the head's failed run, or the
/// contiguous collect run it starts.
fn oldest_batch(pending: &[QueuedInput]) -> Vec<QueuedInput> {
    let Some(head) = pending.first() else {
        return Vec::new();
    };
    if let Some(origin_run) = super::usage_limit::retry_origin_run_of_input(&head.input_id) {
        return pending
            .iter()
            .filter(|q| {
                super::usage_limit::retry_origin_run_of_input(&q.input_id) == Some(origin_run)
            })
            .cloned()
            .collect();
    }
    if head.mode == InputMode::Collect {
        pending
            .iter()
            .take_while(|q| q.mode == InputMode::Collect)
            .cloned()
            .collect()
    } else {
        vec![head.clone()]
    }
}

/// Native compaction must occupy a run on its own, including in collect mode.
pub fn split_compact_controls(
    mut batch: Vec<QueuedInput>,
    driver: &goat2_contracts::EngineDriver,
) -> Vec<QueuedInput> {
    let at = batch.iter().position(|q| {
        if !q.attachments.is_empty() || !q.context_records.is_empty() {
            return false;
        }
        matches!(
            goat2_engine_api::classify_input(driver, &q.text, false),
            goat2_engine_api::EngineInputKind::Compact { .. }
        )
    });
    if let Some(at) = at {
        batch.truncate(if at == 0 { 1 } else { at });
    }
    batch
}

pub fn editable(q: &QueuedInput, text: Option<&str>) -> Result<(), Refusal> {
    if child(q) {
        return Err(Refusal::new(
            Reason::NotAllowed,
            "child-completion wakes cannot be edited or cancelled",
        ));
    }
    if text.is_some() && super::persistence::is_resume(&q.input_id) {
        return Err(Refusal::new(
            Reason::NotAllowed,
            "Cancel the resume to send a different message.",
        ));
    }
    if text.is_some_and(|text| text.trim().is_empty()) {
        return Err(Refusal::new(
            Reason::InvalidRequest,
            "queued input text cannot be blank",
        ));
    }
    Ok(())
}

/// Simulate the fold's ordered position changes, including unnamed starting inputs.
pub fn reorder(pending: &[QueuedInput], moved: &[InputId]) -> Result<(), Refusal> {
    let mut result: Vec<_> = pending.iter().collect();
    for (position, id) in moved.iter().enumerate() {
        let Some(index) = result.iter().position(|q| q.input_id == *id) else {
            return Err(Refusal::new(
                Reason::NotQueued,
                "the input is no longer queued",
            ));
        };
        let item = result.remove(index);
        result.insert(position.min(result.len()), item);
    }
    let before: Vec<_> = pending
        .iter()
        .enumerate()
        .filter(|(_, q)| child(q))
        .map(|(i, q)| (i, &q.input_id))
        .collect();
    let after: Vec<_> = result
        .iter()
        .enumerate()
        .filter(|(_, q)| child(q))
        .map(|(i, q)| (i, &q.input_id))
        .collect();
    if before != after {
        return Err(Refusal::new(
            Reason::NotAllowed,
            "child-completion wakes cannot be moved or reordered",
        ));
    }
    // Ordinary inputs cannot cross a child-completion wake in either direction (including
    // swaps across a child that leave the child's numeric index unchanged).
    for (ci, c) in pending.iter().enumerate() {
        if !child(c) {
            continue;
        }
        let Some(new_ci) = result.iter().position(|q| q.input_id == c.input_id) else {
            continue;
        };
        for (oi, o) in pending.iter().enumerate() {
            if child(o) {
                continue;
            }
            if let Some(new_oi) = result.iter().position(|q| q.input_id == o.input_id)
                && (oi < ci) != (new_oi < new_ci)
            {
                return Err(Refusal::new(
                    Reason::NotAllowed,
                    "child-completion wakes cannot be moved or reordered",
                ));
            }
        }
    }
    Ok(())
}

pub struct PromoteState {
    pub continuation: bool,
    pub running: bool,
    pub stopping: bool,
    pub resend_blocked: bool,
    pub steerable: bool,
    pub turn_ready: bool,
}

pub fn promote(q: Option<&QueuedInput>, state: PromoteState) -> Result<(), Refusal> {
    let q = q.ok_or_else(|| Refusal::new(Reason::NotQueued, "the input is no longer queued"))?;
    let reason = if state.continuation || super::persistence::is_resume(&q.input_id) {
        Some("an engine continuation cannot be steered")
    } else if child(q) {
        Some("a child-completion wake cannot be steered")
    } else if !state.running {
        Some("no active run to steer into")
    } else if state.stopping {
        Some("the active run is stopping; the message stays queued")
    } else if state.resend_blocked {
        Some("a resend decision is pending; the message stays queued")
    } else if !state.steerable {
        Some("the active engine session cannot be steered")
    } else if !state.turn_ready {
        Some("the running turn is still starting; the message stays queued")
    } else {
        None
    };
    match reason {
        Some(message) => Err(Refusal::new(Reason::SteerRefused, message)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::ThreadId;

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
    fn codex_control_commands_split_collect_runs_without_losing_order() {
        fn split_codex_controls(batch: Vec<QueuedInput>) -> Vec<QueuedInput> {
            split_compact_controls(batch, &goat2_contracts::EngineDriver::Codex)
        }
        let a = input("a", InputMode::Collect, false);
        let compact = input("/compact", InputMode::Collect, false);
        let b = input("b", InputMode::Collect, false);
        assert_eq!(
            ids(&split_codex_controls(vec![
                a.clone(),
                compact.clone(),
                b.clone()
            ])),
            ids(std::slice::from_ref(&a))
        );
        assert_eq!(
            ids(&split_codex_controls(vec![compact.clone(), b.clone()])),
            ids(&[compact])
        );
        assert_eq!(
            ids(&split_codex_controls(vec![a.clone(), b.clone()])),
            ids(&[a, b])
        );
        let prompt = input("/compact extra", InputMode::Collect, false);
        let next = input("after", InputMode::Collect, false);
        assert_eq!(
            ids(&split_codex_controls(vec![prompt.clone(), next.clone()])),
            ids(&[prompt])
        );
    }

    #[test]
    fn pi_and_omo_compaction_split_collect_but_structured_compact_does_not() {
        for pi in [
            goat2_contracts::EngineDriver::Pi,
            goat2_contracts::EngineDriver::Omo,
        ] {
            let normal = input("first", InputMode::Collect, false);
            let compact = input(" /compact notes", InputMode::Collect, false);
            let after = input("after", InputMode::Collect, false);
            assert_eq!(
                ids(&split_compact_controls(
                    vec![normal.clone(), compact.clone(), after.clone()],
                    &pi
                )),
                ids(std::slice::from_ref(&normal))
            );
            assert_eq!(
                ids(&split_compact_controls(
                    vec![compact.clone(), after.clone()],
                    &pi
                )),
                ids(std::slice::from_ref(&compact))
            );
            let mut structured = compact;
            structured
                .context_records
                .push(goat2_contracts::ComposerContextRecord::App {
                    mention_id: "m".into(),
                    app_bundle_id: "test.app".into(),
                    name: None,
                });
            assert_eq!(
                ids(&split_compact_controls(
                    vec![structured.clone(), after.clone()],
                    &pi
                )),
                ids(&[structured, after])
            );
        }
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
        let codex = goat2_contracts::EngineDriver::Codex;
        let a = input("a", InputMode::Collect, false);
        let goal = with_text("goal", "/goal ship the release", InputMode::Collect);
        let b = input("b", InputMode::Collect, false);
        assert_eq!(
            ids(&split_compact_controls(
                vec![a.clone(), goal.clone(), b.clone()],
                &codex
            )),
            ids(std::slice::from_ref(&a))
        );
        assert_eq!(
            ids(&split_compact_controls(vec![goal.clone(), b.clone()], &codex)),
            ids(std::slice::from_ref(&goal))
        );
        let mut compact = with_text("compact", "/compact", InputMode::Collect);
        compact.context_records.push(app_record());
        assert_eq!(
            ids(&split_compact_controls(
                vec![a.clone(), compact.clone(), b.clone()],
                &codex
            )),
            ids(std::slice::from_ref(&a))
        );
        assert_eq!(
            ids(&split_compact_controls(vec![compact.clone(), b], &codex)),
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
                    instance_id: "codex".into(),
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
        assert_eq!(
            ids(&coding(&[steer.clone(), f1.clone()])),
            ids(&[steer])
        );
        // On a bot thread the person goes first, but only neighbours in the real queue coalesce.
        let c = input("c", InputMode::Followup, true);
        let p3 = input("p3", InputMode::Followup, false);
        assert_eq!(
            runs(vec![f1.clone(), f2.clone(), c.clone(), p3.clone()], bot),
            vec![ids(&[f1, f2]), ids(&[p3]), ids(&[c])]
        );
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
}
