//! Validation and preparation of a merge-back source.

use goat2_contracts::{ForkedFrom, LogEvent, LogLine, RunId, RunOutcome, ThreadCard, ThreadCursor};

use super::{ForkResult, command_error, merge_summary, source};
use crate::{api::Reason, mcp::key_domains::merge_back::Boundary, store::ThreadStore};

/// Convert only a checked, nonempty cursor for the target incarnation into a durable
/// admission boundary. The actor must still perform its checked append against `cursor`.
pub(crate) fn admission_boundary(
    target: &ThreadCard,
    cursor: &ThreadCursor,
) -> ForkResult<Boundary> {
    let epoch = cursor.epoch.as_str();
    if cursor.seq == 0
        || cursor.epoch != target.epoch
        || !uuid::Uuid::parse_str(epoch).is_ok_and(|id| id.to_string() == epoch)
    {
        return Err(command_error(
            Reason::UnknownOutcome,
            "merge target boundary is unavailable or inconsistent",
        ));
    }
    Ok(Boundary {
        epoch: epoch.to_owned(),
        lower_seq: cursor.seq,
        incarnation: epoch.to_owned(),
    })
}

/// Validate the direct fork relationship before reading or sending any source content.
pub(crate) fn validate_lineage(source: &ThreadCard, target: &ThreadCard) -> ForkResult<()> {
    let origin = source
        .forked_from
        .as_ref()
        .ok_or_else(|| command_error(Reason::NotAllowed, "merge source is not a direct fork"))?;
    if source.id == target.id
        || origin.thread_id != target.id
        || origin.epoch.as_ref() != Some(&target.epoch)
        || matches!((&source.project_id, &target.project_id), (Some(a), Some(b)) if a != b)
    {
        return Err(command_error(
            Reason::NotAllowed,
            "merge source lineage does not match target",
        ));
    }
    if target.archived_at.is_some() {
        return Err(command_error(
            Reason::NotAllowed,
            "merge target is archived",
        ));
    }
    Ok(())
}

/// Select a completed run and render its bounded delta. Source and target cards must come
/// from checked lookups; the actor still checks the target under its append lock.
pub(crate) fn prepare(
    store: &dyn ThreadStore,
    source_card: &ThreadCard,
    target: &ThreadCard,
    lines: &[LogLine],
    run: Option<&RunId>,
) -> ForkResult<(ForkedFrom, String)> {
    validate_lineage(source_card, target)?;
    if let Some(run) = run
        && !lines.iter().any(|line| {
            matches!(&line.event,
            LogEvent::RunStarted(started) if &started.run_id == run)
                || matches!(&line.event, LogEvent::RunFinished(finished) if &finished.run_id == run)
        })
    {
        return Err(Box::new(crate::api::CommandError {
            code: crate::api::AgentSurfaceErrorCode::FailedPrecondition,
            reason: "run_not_found".into(),
            message: "merge source run not found".into(),
            retryable: false,
            details: None,
        }));
    }
    if let Some(run) = run
        && !lines.iter().any(|line| {
            matches!(&line.event,
            LogEvent::RunFinished(finished) if &finished.run_id == run)
        })
    {
        return Err(Box::new(crate::api::CommandError {
            code: crate::api::AgentSurfaceErrorCode::FailedPrecondition,
            reason: "run_not_completed".into(),
            message: "merge source run is not completed".into(),
            retryable: false,
            details: None,
        }));
    }
    let point = source::resolve_source_point(source_card, lines, run)?;
    if point.outcome != RunOutcome::Completed {
        return Err(Box::new(crate::api::CommandError {
            code: crate::api::AgentSurfaceErrorCode::FailedPrecondition,
            reason: "run_not_completed".into(),
            message: "merge source run is not completed".into(),
            retryable: false,
            details: None,
        }));
    }
    if lines.iter().any(|line| {
        line.seq > point.forked_from.seq
            && matches!(
                line.event,
                LogEvent::RunStarted(_) | LogEvent::RunAccepted(_)
            )
    }) {
        return Err(command_error(
            Reason::StaleRun,
            "merge source moved past the selected run",
        ));
    }
    let summary = merge_summary::render_merge_summary(store, &point.forked_from, lines)?;
    Ok((point.forked_from, summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{Epoch, ProjectId, ThreadId};

    fn cards() -> (ThreadCard, ThreadCard) {
        let mut target: ThreadCard = serde_json::from_str(include_str!(
            "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        target.id = ThreadId::new("target");
        target.archived_at = None;
        target.project_id = Some(ProjectId::new("project"));
        let mut source = target.clone();
        source.id = ThreadId::new("source");
        source.forked_from = Some(ForkedFrom {
            thread_id: target.id.clone(),
            epoch: Some(target.epoch.clone()),
            seq: 1,
            run_id: None,
        });
        (source, target)
    }

    #[test]
    fn fork_merge_refuses_noncompleted_run_with_named_precondition() {
        use goat2_contracts::{AgentSurfaceErrorCode, LogEvent, RunFinished};
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let (source, target) = cards();
        let run = RunId::new("failed");
        let lines = vec![LogLine::new(
            1,
            "2026-11-29T00:00:00Z",
            LogEvent::RunFinished(RunFinished {
                initial_recovery: None,
                run_id: run.clone(),
                outcome: RunOutcome::Failed,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            }),
        )];
        let error = prepare(&store, &source, &target, &lines, Some(&run)).unwrap_err();
        assert_eq!(error.code, AgentSurfaceErrorCode::FailedPrecondition);
        assert_eq!(error.reason, "run_not_completed");
        assert!(!error.retryable);
    }

    #[test]
    fn merge_back_lineage_requires_direct_matching_incarnation_and_project() {
        let (source, target) = cards();
        assert!(validate_lineage(&source, &target).is_ok());
        let mut changed = source.clone();
        changed.forked_from.as_mut().unwrap().thread_id = ThreadId::new("other");
        assert!(validate_lineage(&changed, &target).is_err());
        changed = source.clone();
        changed.forked_from.as_mut().unwrap().epoch = None;
        assert!(validate_lineage(&changed, &target).is_err());
        changed.forked_from.as_mut().unwrap().epoch = Some(Epoch::new("different"));
        assert!(validate_lineage(&changed, &target).is_err());
        changed = source.clone();
        changed.project_id = Some(ProjectId::new("other"));
        assert!(validate_lineage(&changed, &target).is_err());
        let mut archived = target.clone();
        archived.archived_at = Some("2026-01-01T00:00:00Z".into());
        assert!(validate_lineage(&source, &archived).is_err());
    }

    #[test]
    fn merge_back_boundary_requires_checked_canonical_target_incarnation() {
        let (_, mut target) = cards();
        target.epoch = Epoch::new("123e4567-e89b-42d3-a456-426614174000");
        let mut cursor = ThreadCursor {
            epoch: target.epoch.clone(),
            seq: 7,
        };
        let boundary = admission_boundary(&target, &cursor).unwrap();
        assert_eq!(boundary.epoch, boundary.incarnation);
        assert_eq!(boundary.lower_seq, 7);
        cursor.seq = 0;
        assert!(admission_boundary(&target, &cursor).is_err());
        cursor.seq = 7;
        cursor.epoch = Epoch::new("123e4567-e89b-42d3-a456-426614174001");
        assert!(admission_boundary(&target, &cursor).is_err());
        target.epoch = Epoch::new("not-a-uuid");
        cursor.epoch = target.epoch.clone();
        assert!(admission_boundary(&target, &cursor).is_err());
    }
}
