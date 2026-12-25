//! Writes a converted GOAT 1 thread into the staging store ([crate::history_import]).

use super::convert::ThreadPlan;
use super::source::AttachmentFiles;
use crate::history_import::{Counts, Staging};

/// Part of the staging folder's name.
pub(super) const IMPORTER: &str = "goat1";

/// Write one planned thread into the staging store. An item the store refuses is left out and
/// counted; anything else fails the thread (its staged folder is never installed).
pub(super) fn stage_thread(
    staging: &Staging,
    plan: &ThreadPlan,
    files: &AttachmentFiles,
) -> Result<Counts, String> {
    let mut counts = Counts::default();
    staging.create(&plan.id, plan.created.clone(), &plan.created_at)?;
    for run in &plan.runs {
        staging.run(&plan.id, run, &|id| files.read(id), &mut counts)?;
    }
    if let Some(at) = &plan.archive_at {
        staging.archive(&plan.id, at)?;
    }
    Ok(counts)
}
