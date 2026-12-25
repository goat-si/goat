//! External job threads a `foldExternalJobs` subscription leaves out of project pages.

use super::*;

/// A quiet thread the client lists under its external job. An archived one is not quiet: archived pages count it.
pub(super) fn folded_job(card: &ThreadCard) -> bool {
    card.external_job_id.is_some() && card.launched_by.is_none() && quiet(card)
}

/// The folded job threads of one machine's cards that no other card there needs beside it.
pub(super) fn folded(cards: &[&ThreadCard]) -> Vec<ThreadId> {
    let family = family_ids(cards);
    cards
        .iter()
        .filter(|c| folded_job(c) && !family.contains(c.id.as_str()))
        .map(|c| c.id.clone())
        .collect()
}
