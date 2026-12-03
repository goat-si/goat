//! Queue selection and mutation policy.

use super::actor::Refusal;
use crate::api::commands::Reason;
use goat2_contracts::{InputId, InputMode, InputSource, QueuedInput};

fn child(q: &QueuedInput) -> bool {
    matches!(q.source, InputSource::Child { .. })
}

pub(super) fn take_batch(pending: &[QueuedInput]) -> Vec<QueuedInput> {
    if let Some(q) = pending.iter().find(|q| q.mode == InputMode::Interrupt) {
        return vec![q.clone()];
    }
    let children: Vec<_> = pending.iter().filter(|q| child(q)).cloned().collect();
    if !children.is_empty() {
        return children;
    }
    let Some(head) = pending.first() else {
        return Vec::new();
    };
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
pub(super) fn split_compact_controls(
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

pub(super) fn editable(q: &QueuedInput, text: Option<&str>) -> Result<(), Refusal> {
    if child(q) {
        return Err(Refusal::new(
            Reason::NotAllowed,
            "child-completion wakes cannot be edited or cancelled",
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
pub(super) fn reorder(pending: &[QueuedInput], moved: &[InputId]) -> Result<(), Refusal> {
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

pub(super) struct PromoteState {
    pub continuation: bool,
    pub running: bool,
    pub stopping: bool,
    pub resend_blocked: bool,
    pub steerable: bool,
    pub turn_ready: bool,
}

pub(super) fn promote(q: Option<&QueuedInput>, state: PromoteState) -> Result<(), Refusal> {
    let q = q.ok_or_else(|| Refusal::new(Reason::NotQueued, "the input is no longer queued"))?;
    let reason = if state.continuation {
        Some("an engine continuation cannot be steered")
    } else if child(q) {
        Some("a child-completion wake cannot be steered")
    } else if !state.running {
        Some("no active run to steer into")
    } else if state.stopping {
        Some("the active run is stopping; the message stays queued")
    } else if state.resend_blocked {
        Some("a resend decision is pending; the message stays queued")
    } else if !state.steerable || !state.turn_ready {
        Some("the active engine session cannot be steered")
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
        }
    }
    fn ids(items: &[QueuedInput]) -> Vec<InputId> {
        items.iter().map(|q| q.input_id.clone()).collect()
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

    #[test]
    fn batches_interrupts_then_all_children_or_contiguous_collect() {
        let h = input("h", InputMode::Collect, false);
        let c1 = input("c1", InputMode::Followup, true);
        let c2 = input("c2", InputMode::Collect, true);
        let h2 = input("h2", InputMode::Collect, false);
        assert_eq!(
            ids(&take_batch(&[
                h.clone(),
                c1.clone(),
                h2.clone(),
                c2.clone()
            ])),
            ids(&[c1, c2])
        );
        let interrupt = input("i", InputMode::Interrupt, false);
        assert_eq!(
            ids(&take_batch(&[h.clone(), interrupt.clone()])),
            ids(&[interrupt])
        );
        let c = input("child", InputMode::Followup, true);
        let interrupt = input("interrupt", InputMode::Interrupt, false);
        assert_eq!(ids(&take_batch(&[c, interrupt.clone()])), ids(&[interrupt]));
        assert_eq!(
            ids(&take_batch(&[
                h.clone(),
                h2.clone(),
                input("end", InputMode::Followup, false)
            ])),
            ids(&[h, h2])
        );
        assert!(take_batch(&[]).is_empty());
        let first = input("first", InputMode::Followup, false);
        assert_eq!(
            ids(&take_batch(&[
                first.clone(),
                input("second", InputMode::Collect, false)
            ])),
            ids(&[first])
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
