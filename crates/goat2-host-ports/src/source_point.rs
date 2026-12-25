//! Where `thread.fork` and `thread.merge_back` start from. The router refuses an unusable source
//! point before anyone is asked for approval, and the host effect refuses it for every other way in.

use goat2_contracts::RunId;

use crate::api::{ErrorCode, MergeBackSourcePoint, SurfaceError};

/// The run the source point names; `None` is the latest stable one.
///
/// The tool schemas offer no checkpoint, but it still decodes: a caller that learnt it from an
/// older schema gets this refusal, never retryable, and not an argument error.
pub fn selected_run(point: MergeBackSourcePoint) -> Result<Option<RunId>, Box<SurfaceError>> {
    match point {
        MergeBackSourcePoint::LatestStable => Ok(None),
        MergeBackSourcePoint::Run { run_id } => Ok(Some(run_id)),
        MergeBackSourcePoint::Checkpoint { .. } => Err(Box::new(SurfaceError::new(
            ErrorCode::Unavailable,
            "not_available",
            "checkpoint source points are not supported; pass a run or latest_stable",
            false,
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_or_the_latest_stable_one_is_selected_and_a_checkpoint_is_refused() {
        let select = |point: &str| selected_run(serde_json::from_str(point).unwrap());
        assert_eq!(select(r#"{"type":"latest_stable"}"#).unwrap(), None);
        assert_eq!(
            select(r#"{"type":"run","runId":"r"}"#).unwrap(),
            Some(RunId::new("r"))
        );
        let refused = select(r#"{"type":"checkpoint","checkpointId":"turn:1"}"#).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Unavailable);
        assert_eq!(refused.reason, "not_available");
        assert!(!refused.retryable);
        assert!(refused.details.is_none());
    }
}
