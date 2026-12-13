//! Pure queue mutation and selection policy (extracted from `goat2-host-core/src/core/queue_policy.rs`).

use goat2_contracts::{EngineDriver, InputId, InputSource, QueuedInput};

use crate::api::Reason;

fn is_child(q: &QueuedInput) -> bool {
    matches!(q.source, InputSource::Child { .. })
}

/// Native compaction must occupy a run on its own, including in collect mode.
pub fn split_compact_controls(
    mut batch: Vec<QueuedInput>,
    driver: &EngineDriver,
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

pub fn check_editable(q: &QueuedInput, text: Option<&str>) -> Result<(), (Reason, &'static str)> {
    if is_child(q) {
        return Err((
            Reason::NotAllowed,
            "child-completion wakes cannot be edited or cancelled",
        ));
    }
    if text.is_some_and(|text| text.trim().is_empty()) {
        return Err((Reason::InvalidRequest, "queued input text cannot be blank"));
    }
    Ok(())
}

/// Simulate the fold's ordered position changes, including unnamed starting inputs.
pub fn check_reorder(
    pending: &[QueuedInput],
    moved: &[InputId],
) -> Result<(), (Reason, &'static str)> {
    let mut result: Vec<_> = pending.iter().collect();
    for (position, id) in moved.iter().enumerate() {
        let Some(index) = result.iter().position(|q| q.input_id == *id) else {
            return Err((Reason::NotQueued, "the input is no longer queued"));
        };
        let item = result.remove(index);
        result.insert(position.min(result.len()), item);
    }
    let before: Vec<_> = pending
        .iter()
        .enumerate()
        .filter(|(_, q)| is_child(q))
        .map(|(i, q)| (i, &q.input_id))
        .collect();
    let after: Vec<_> = result
        .iter()
        .enumerate()
        .filter(|(_, q)| is_child(q))
        .map(|(i, q)| (i, &q.input_id))
        .collect();
    if before != after {
        return Err((
            Reason::NotAllowed,
            "child-completion wakes cannot be moved or reordered",
        ));
    }
    for (ci, c) in pending.iter().enumerate() {
        if !is_child(c) {
            continue;
        }
        let Some(new_ci) = result.iter().position(|q| q.input_id == c.input_id) else {
            continue;
        };
        for (oi, o) in pending.iter().enumerate() {
            if is_child(o) {
                continue;
            }
            if let Some(new_oi) = result.iter().position(|q| q.input_id == o.input_id)
                && (oi < ci) != (new_oi < new_ci)
            {
                return Err((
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

pub fn check_promote(
    q: Option<&QueuedInput>,
    state: PromoteState,
) -> Result<(), (Reason, &'static str)> {
    let q = q.ok_or((Reason::NotQueued, "the input is no longer queued"))?;
    let reason = if state.continuation {
        Some("an engine continuation cannot be steered")
    } else if is_child(q) {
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
        Some(message) => Err((Reason::SteerRefused, message)),
        None => Ok(()),
    }
}
