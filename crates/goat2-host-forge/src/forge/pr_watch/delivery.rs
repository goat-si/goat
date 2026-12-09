//! The text and bookkeeping of sending watch updates to a thread: the actor's refusal reasons, the
//! closing note, one input for several updates, and recording what an input delivered. Moved out
//! of goat2-host-core core/pr_watch/batch.rs (Wave F).

use goat2_contracts::ThreadId;

use super::model::{Pending, Watch};

/// The closing note of a progress update (one per block when several PRs report together).
pub const PROGRESS_NOTE: &str = "Look into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch first so the thread returns to their inbox.";

/// The actor's refusal of a watch update while the thread's turn runs: the update waits.
pub const HELD: &str = "pull request watch updates wait until the turn ends";

/// The actor's refusal while another task holds the watch lock (it never waits for it).
pub const BUSY: &str = "pull request watch is busy";

/// The actor's refusal of a block of several PRs while a person holds the thread's queue: there
/// each update queues alone, under its own id, so unwatching a PR cancels exactly its update.
pub const SPLIT: &str = "pull request watch updates queue one by one while held";

/// Whether a watch input carries the updates of several PRs.
pub fn is_block(id: &str) -> bool {
    id.starts_with("pr-watch:") && id.contains(":batch_")
}

/// The text of one input carrying `texts` (oldest first). Several updates share one closing note.
pub fn compose(texts: &[&str]) -> String {
    if let [only] = texts {
        return (*only).to_owned();
    }
    let mut note = false;
    let parts: Vec<&str> = texts
        .iter()
        .map(|text| match text.strip_suffix(PROGRESS_NOTE) {
            Some(body) => {
                note = true;
                body.trim_end()
            }
            None => text,
        })
        .collect();
    let mut out = format!(
        "Updates on {} pull requests GOAT is watching for you, oldest first:\n\n{}",
        texts.len(),
        parts.join("\n\n")
    );
    if note {
        out.push_str("\n\nLook into each item and act on it as your task requires. These PRs stay linked and watched, so do not link, watch, or list them again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch for each watched PR first so the thread returns to their inbox.");
    }
    out
}

/// Records the thread's updates whose input `delivered` names as delivered. Returns whether
/// anything changed and whether a watch ended.
pub fn record(
    watches: &mut Vec<Watch>,
    thread: &ThreadId,
    delivered: impl Fn(&Pending) -> bool,
) -> (bool, bool) {
    let (mut changed, mut ended) = (false, false);
    let mut index = 0;
    while index < watches.len() {
        let w = &mut watches[index];
        if &w.thread_id == thread
            && let Some(pending) = w.pending.take_if(|p| delivered(p))
        {
            changed = true;
            if pending.ended {
                watches.remove(index);
                ended = true;
                continue;
            }
            let id = pending.delivery().to_owned();
            w.retained_context
                .retain(|event| !pending.context_ids.contains(&event.id));
            w.cursor = pending.cursor;
            if !w.delivered_wakes.contains(&id) {
                w.delivered_wakes.push(id);
            }
        }
        index += 1;
    }
    (changed, ended)
}
