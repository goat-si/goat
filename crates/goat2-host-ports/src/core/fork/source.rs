//! Select a finished source boundary and the safe fork mechanism.

use goat2_contracts::{
    EngineRef, EngineTurnRef, ForkedFrom, LogEvent, LogLine, NativeRefStrength,
    ProviderCapabilities, RunId, RunOutcome, ThreadCard, ThreadId,
};
use goat2_engine_api::EngineError;

use super::{ForkResult, command_error};
use crate::api::Reason;
use crate::store::ThreadStore;

// Follow-up (P2, fresh review of ac75b680): collection holds the whole lineage in memory before rendering; bounded streaming must keep oldest-first rendering, blob omission markers and source-point adjacency identical.
/// Read complete history in chronological order. Call off the async runtime.
pub fn read_source_lines(store: &dyn ThreadStore, id: &ThreadId) -> ForkResult<Vec<LogLine>> {
    const PAGE_SIZE: usize = 128;
    let mut before = u64::MAX;
    let mut pages = Vec::new();
    loop {
        let (lines, more) = store.read_page(id, before, PAGE_SIZE).map_err(|err| {
            command_error(Reason::Internal, format!("cannot read fork source: {err}"))
        })?;
        if more && lines.first().is_none_or(|first| first.seq >= before) {
            return Err(command_error(
                Reason::Internal,
                "fork source paging made no progress",
            ));
        }
        if let Some(first) = lines.first() {
            before = first.seq;
        }
        pages.push(lines);
        if !more {
            break;
        }
    }
    Ok(pages.into_iter().rev().flatten().collect())
}

fn supports_portable(caps: &ProviderCapabilities) -> bool {
    caps.context.accepts_synthetic_user_context
        && caps.context.can_consume_handoff_summaries
        && caps.context.supports_full_thread_handoff
}

/// Only Unsupported guarantees the native operation had no effect. Preserve all other errors.
pub fn native_fork_fallback(
    error: EngineError,
    caps: &ProviderCapabilities,
) -> Result<ForkStrategy, Box<EngineError>> {
    if matches!(error, EngineError::Unsupported(_)) && supports_portable(caps) {
        Ok(ForkStrategy::Portable)
    } else {
        Err(Box::new(error))
    }
}

#[derive(Debug, Clone)]
pub struct SourcePoint {
    pub forked_from: ForkedFrom,
    pub engine_ref: Option<EngineRef>,
    pub engine_turn_ref: Option<EngineTurnRef>,
    pub outcome: RunOutcome,
    pub native_head: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForkStrategy {
    Native,
    Portable,
}

pub fn resolve_source_point(
    card: &ThreadCard,
    lines: &[LogLine],
    requested: Option<&RunId>,
) -> ForkResult<SourcePoint> {
    let active_branch_runs = if requested.is_none()
        && lines
            .iter()
            .any(|line| matches!(line.event, LogEvent::BranchSwitched(_)))
    {
        let tree = crate::core::branch::BranchTree::from_lines(lines, None);
        Some(tree.ancestor_set(tree.active_head.as_ref()))
    } else {
        None
    };
    let selected = lines.iter().enumerate().rev().find_map(|(index, line)| {
        let LogEvent::RunFinished(finished) = &line.event else {
            return None;
        };
        match requested {
            Some(run_id) if &finished.run_id == run_id => Some((index, line.seq, finished)),
            None if finished.outcome == RunOutcome::Completed
                && active_branch_runs
                    .as_ref()
                    .is_none_or(|active| active.contains(&finished.run_id)) =>
            {
                let next = lines.get(index + 1)?;
                matches!(&next.event, LogEvent::Checkpoint(_))
                    .then_some((index, next.seq, finished))
            }
            _ => None,
        }
    });
    let (index, seq, finished) = selected
        .ok_or_else(|| command_error(Reason::NotAvailable, "no eligible finished source run"))?;
    if !matches!(
        finished.outcome,
        RunOutcome::Completed | RunOutcome::Failed | RunOutcome::Interrupted
    ) {
        return Err(command_error(
            Reason::NotAvailable,
            "source run outcome is unknown",
        ));
    }
    let run_lines = &lines[..index];
    let mut current_ref = None;
    let mut engine_ref = None;
    for line in run_lines {
        match &line.event {
            LogEvent::ThreadCreated(created) if created.engine_ref.is_some() => {
                current_ref.clone_from(&created.engine_ref);
            }
            LogEvent::Checkpoint(checkpoint) if checkpoint.card.engine_ref.is_some() => {
                current_ref.clone_from(&checkpoint.card.engine_ref);
            }
            LogEvent::RunStarted(started) => {
                if started.engine_ref.is_some() {
                    current_ref.clone_from(&started.engine_ref);
                }
                if started.run_id == finished.run_id {
                    engine_ref = current_ref.clone();
                }
            }
            _ => {}
        }
    }
    // The run's own `run.accepted` decides; an engine-less one (imported history) has no turn.
    let engine_turn_ref = run_lines
        .iter()
        .rev()
        .find_map(|line| match &line.event {
            LogEvent::RunAccepted(accepted) if accepted.run_id == finished.run_id => {
                Some(accepted.engine_turn_ref.clone())
            }
            _ => None,
        })
        .flatten();
    let native_head = engine_ref.is_some()
        && engine_ref == card.engine_ref
        && !lines[index + 1..].iter().any(|line| {
            matches!(
                &line.event,
                LogEvent::RunStarted(_) | LogEvent::RunAccepted(_)
            )
        });
    Ok(SourcePoint {
        forked_from: ForkedFrom {
            thread_id: card.id.clone(),
            epoch: Some(card.epoch.clone()),
            seq,
            run_id: Some(finished.run_id.clone()),
        },
        engine_ref,
        engine_turn_ref,
        outcome: finished.outcome.clone(),
        native_head,
    })
}

pub fn choose_strategy(
    card: &ThreadCard,
    point: &SourcePoint,
    source_busy: bool,
    target_cwd_changed: bool,
    caps: &ProviderCapabilities,
) -> ForkResult<ForkStrategy> {
    let source = point.engine_ref.as_ref();
    let same_provider = source
        .zip(card.engine_ref.as_ref())
        .is_some_and(|(source, current)| source.driver == current.driver);
    let valid_thread = source.is_some_and(|source| !source.id.trim().is_empty())
        && caps.identity.native_thread_ids == NativeRefStrength::Strong;
    let valid_turn = point.engine_turn_ref.as_ref().is_some_and(|turn| {
        !turn.id.trim().is_empty() && source.is_some_and(|source| turn.driver == source.driver)
    }) && caps.identity.native_turn_ids == NativeRefStrength::Strong;
    let native = point.outcome == RunOutcome::Completed
        && same_provider
        && valid_thread
        && caps.threads.can_fork_thread
        && (!target_cwd_changed || caps.threads.fork_honors_target_cwd == Some(true))
        && (!source_busy || caps.threads.can_fork_while_source_running == Some(true))
        && ((point.native_head && !source_busy) || (caps.threads.can_fork_from_turn && valid_turn));
    if native {
        Ok(ForkStrategy::Native)
    } else if supports_portable(caps) {
        Ok(ForkStrategy::Portable)
    } else {
        Err(command_error(
            Reason::NotAvailable,
            "no supported fork strategy",
        ))
    }
}
