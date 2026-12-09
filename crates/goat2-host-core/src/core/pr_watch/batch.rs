//! Sending a thread's pending pull request watch updates (see the parent module): one input for all
//! of them, steered into a running turn the engine can steer or else sent once the thread is idle,
//! exactly once across restarts.
//!
//! The input's client request id is written into every update it carries (`Pending::batch`)
//! before it is sent, so a sweep after a crash finds it in the thread's log and records the updates
//! as delivered instead of sending them again. The thread's actor refuses a watch update while a
//! turn runs that it cannot steer into ([HELD]); the updates then wait, and the actor calls
//! [flush_soon] once it is idle.

use super::{
    Host, Msg, NewInput, PROGRESS_NOTE, Pending, Watch, commands, eligible, path, read,
    remove_generation, save_and_sync,
};
use goat2_contracts::{InputMode, InputSource, LogEvent, ThreadId};
use std::collections::HashSet;

/// The actor's refusal of a watch update while the thread's turn runs: the update waits.
pub(crate) const HELD: &str = "pull request watch updates wait until the turn ends";
/// The actor's refusal while another task holds the watch lock (it never waits for it).
pub(crate) const BUSY: &str = "pull request watch is busy";
/// The actor's refusal of a block of several PRs while a person holds the thread's queue: there
/// each update queues alone, under its own id, so unwatching a PR cancels exactly its update.
pub(crate) const SPLIT: &str = "pull request watch updates queue one by one while held";

/// Whether a watch input carries the updates of several PRs.
pub(crate) fn is_block(id: &str) -> bool {
    id.starts_with("pr-watch:") && id.contains(":batch_")
}

/// What one send did.
enum Sent {
    /// Nothing more to send now (sent, held, or nothing waited).
    Done,
    /// The thread wants the updates one by one.
    Split,
    /// One update went alone and others still wait.
    More,
}

/// Sends the thread's pending updates soon, from outside its actor (the actor calls this when it
/// is idle again after it held one).
pub(crate) fn flush_soon(host: &Host, thread: &ThreadId) {
    let host_for_task = host.clone();
    let thread = thread.clone();
    let task = tokio::spawn(async move {
        if let Err(error) = flush(&host_for_task, &thread).await {
            tracing::debug!(thread = %thread, %error, "pull request watch delivery failed");
        }
    });
    host.track(&task);
}

/// At most one flush per thread at a time: a second one would send the same updates again under
/// a new id while the first is on its way. A flush asked for meanwhile is not lost: the running one
/// goes again when it is done (the update it would send may be newer than that one's read).
struct Flushing<'a> {
    host: &'a Host,
    thread: ThreadId,
    released: bool,
}

impl<'a> Flushing<'a> {
    fn claim(host: &'a Host, thread: &ThreadId) -> Option<Self> {
        let mut flushing = host
            .inner
            .forge
            .lock_pr_watch_flushing()
            .unwrap_or_else(|p| p.into_inner());
        match flushing.get_mut(thread) {
            Some(again) => {
                *again = true;
                None
            }
            None => {
                flushing.insert(thread.clone(), false);
                Some(Self {
                    host,
                    thread: thread.clone(),
                    released: false,
                })
            }
        }
    }

    /// Whether another flush was asked for meanwhile (this one then goes again); otherwise it
    /// releases the thread in the same step, so a later ask claims it itself.
    fn again(&mut self) -> bool {
        let mut flushing = self
            .host
            .inner
            .forge
            .lock_pr_watch_flushing()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(again) = flushing.get_mut(&self.thread)
            && std::mem::take(again)
        {
            return true;
        }
        flushing.remove(&self.thread);
        self.released = true;
        false
    }
}

impl Drop for Flushing<'_> {
    fn drop(&mut self) {
        if !self.released {
            self.host
                .inner
                .forge
                .lock_pr_watch_flushing()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&self.thread);
        }
    }
}

/// The text of one input carrying `texts` (oldest first). Several updates share one closing note.
fn compose(texts: &[&str]) -> String {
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
fn record(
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

async fn after_record(host: &Host, thread: &ThreadId, ended: bool) {
    if ended {
        host.forge().bump_refresh_epoch();
    }
    host.refresh_pr_card(thread);
    if ended {
        crate::thread_actions::timers::settle_thread_if_due(host, thread).await;
    }
}

/// The ids of the watch inputs already in the thread's log.
async fn accepted(host: &Host, thread: &ThreadId) -> Result<HashSet<String>, String> {
    let store = host.store().clone();
    let thread = thread.clone();
    tokio::task::spawn_blocking(move || {
        store.read_after(&thread, 0).map(|lines| {
            lines
                .into_iter()
                .filter_map(|line| match line.event {
                    LogEvent::InputAccepted(input)
                        if input.client_request_id.starts_with("pr-watch:") =>
                    {
                        Some(input.client_request_id)
                    }
                    _ => None,
                })
                .collect()
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

async fn deliver(host: &Host, thread: &ThreadId, id: &str, text: String) -> Result<(), String> {
    let input = NewInput {
        caller_run: None,
        from: InputSource::System,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text,
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: id.to_owned(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
    };
    commands::ask(host, thread, |tx| Msg::Wake(input, tx))
        .await
        .map(|_| ())
        .map_err(|e| e.message)
}

/// Sends the thread's pending updates as one input. A thread whose turn runs holds them (Ok).
pub(super) async fn flush(host: &Host, thread: &ThreadId) -> Result<(), String> {
    let Some(mut flushing) = Flushing::claim(host, thread) else {
        return Ok(());
    };
    let mut split = false;
    let mut rounds = 0;
    loop {
        rounds += 1;
        match flush_once(host, thread, split).await? {
            Sent::Split if !split => {
                split = true;
                continue;
            }
            Sent::More if rounds < 64 => continue,
            _ => {}
        }
        if !flushing.again() {
            return Ok(());
        }
    }
}

/// Sends the waiting updates as one input, or with `split` the oldest alone under its own id.
async fn flush_once(host: &Host, thread: &ThreadId, split: bool) -> Result<Sent, String> {
    let (id, text) = {
        let _lock = host.inner.forge.lock_pr_watch().await;
        let mut watches = read(&path(host)).map_err(|e| e.to_string())?;
        if !watches
            .iter()
            .any(|w| &w.thread_id == thread && w.pending.is_some())
        {
            return Ok(Sent::Done);
        }
        // Replay: an input the thread took before a crash is recorded, never sent again.
        let taken = accepted(host, thread).await?;
        let (recorded, ended) = record(&mut watches, thread, |p| taken.contains(p.delivery()));
        let mut waiting: Vec<&mut Pending> = watches
            .iter_mut()
            .filter(|w| &w.thread_id == thread)
            .filter_map(|w| w.pending.as_mut())
            .collect();
        waiting.sort_by_key(|p| p.since_ms);
        if split {
            waiting.truncate(1);
        }
        let next = match waiting.as_slice() {
            [] => None,
            [only] => Some(only.id.clone()),
            many => Some(format!(
                "pr-watch:{}:{}",
                if many.iter().any(|p| p.ended) {
                    "terminal"
                } else {
                    "progress"
                },
                crate::util::new_id("batch")
            )),
        };
        let text = compose(&waiting.iter().map(|p| p.text.as_str()).collect::<Vec<_>>());
        let of = waiting.len();
        for pending in &mut waiting {
            pending.batch = next.clone();
            pending.batch_of = Some(of);
        }
        if recorded || next.is_some() {
            save_and_sync(host, &watches).map_err(|e| e.to_string())?;
        }
        drop(_lock);
        if recorded {
            after_record(host, thread, ended).await;
        }
        match next {
            Some(id) => (id, text),
            None => return Ok(Sent::Done),
        }
    };
    // The lock is briefly busy when a sweep and a flush meet: send the same input again (the
    // actor takes one id at most once).
    let mut sent = deliver(host, thread, &id, text.clone()).await;
    for _ in 0..40 {
        if !matches!(&sent, Err(message) if message == BUSY) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        sent = deliver(host, thread, &id, text.clone()).await;
    }
    let _lock = host.inner.forge.lock_pr_watch().await;
    let mut watches = read(&path(host)).map_err(|e| e.to_string())?;
    let (changed, ended) = match &sent {
        Ok(()) => record(&mut watches, thread, |p| {
            p.batch.as_deref() == Some(id.as_str())
        }),
        // Refused because the turn runs: not taken, so the updates wait again and a newer read
        // may replace them. Any other failure keeps the id: the thread may have taken the input
        // with its answer lost, and the next flush finds it in the log before sending anything.
        Err(message) if message == HELD || message == SPLIT => {
            let mut changed = false;
            for w in watches.iter_mut().filter(|w| &w.thread_id == thread) {
                if let Some(p) = w.pending.as_mut()
                    && p.batch.as_deref() == Some(id.as_str())
                {
                    p.batch = None;
                    p.batch_of = None;
                    changed = true;
                }
            }
            (changed, false)
        }
        Err(_) => (false, false),
    };
    if changed {
        save_and_sync(host, &watches).map_err(|e| e.to_string())?;
    }
    let generations: Vec<String> = watches
        .iter()
        .filter(|w| &w.thread_id == thread)
        .map(|w| w.generation.clone())
        .collect();
    let more = watches
        .iter()
        .any(|w| &w.thread_id == thread && w.pending.is_some());
    drop(_lock);
    match sent {
        Ok(()) => {
            after_record(host, thread, ended).await;
            Ok(if split && more {
                Sent::More
            } else {
                Sent::Done
            })
        }
        Err(message) if message == HELD => Ok(Sent::Done),
        Err(message) if message == SPLIT => Ok(Sent::Split),
        Err(message) => {
            // The thread became Done or archived: its watches end without a word.
            if !eligible(host.inner.store.card(thread).as_ref()) {
                for generation in generations {
                    remove_generation(host, &generation)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                return Ok(Sent::Done);
            }
            Err(message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::compose;
    use crate::core::pr_watch::PROGRESS_NOTE;

    #[test]
    fn one_update_is_sent_as_written_and_several_share_one_note() {
        let one = format!(
            "Update on pull request #7 (u7), which GOAT is watching for you:\n- x\n\n{PROGRESS_NOTE}"
        );
        assert_eq!(compose(&[&one]), one);
        let merged = "Pull request #9 (u9) was merged, so GOAT stopped watching it.";
        let block = compose(&[&one, merged]);
        assert!(block.starts_with("Updates on 2 pull requests GOAT is watching for you, oldest first:\n\nUpdate on pull request #7"));
        assert!(block.contains("- x\n\nPull request #9 (u9) was merged"));
        assert!(!block.contains(PROGRESS_NOTE));
        assert_eq!(block.matches("End your turn when you are done").count(), 1);
        let finals = compose(&[merged, merged]);
        assert!(!finals.contains("End your turn"));
    }
}
