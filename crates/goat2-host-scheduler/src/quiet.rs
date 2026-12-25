//! Quiet endings read-mark retention for scheduled runs (moved from `goat2-host-core`, P16-1 C1.4).

use goat2_contracts::{LogEvent, LogLine, RunId, ThreadId};

use crate::core::Host;

pub(crate) use goat2_host_ports::scheduled_tasks::quiet_endings::*;

/// A silent run leaves no unread dot. Nobody read anything, so the phone keeps what it shows. Starting at the person's stored read mark (written from the
/// in-memory mark, so never ahead of it), every news line up to the one marked must belong to
/// this firing (its input or its run's items); the first news line from anyone else stops the
/// mark, so nothing someone else wrote is ever marked read.
pub(crate) async fn keep_read_after_silent_run(
    host: &Host,
    thread: &ThreadId,
    firing_id: &str,
    run_id: Option<&RunId>,
) {
    let Some(run_id) = run_id.cloned() else {
        return;
    };
    let host = host.clone();
    let thread = thread.clone();
    let firing_id = firing_id.to_owned();
    let marked = tokio::task::spawn_blocking(move || {
        let stored = crate::bot::attention::stored_marks(&host.options().data_dir)
            .get(thread.as_str())
            .copied()
            .unwrap_or(0);
        let lines = host.store().read_after(&thread, stored).ok()?;
        let through = own_news_through(&lines, &firing_id, &run_id)?;
        let mark = goat2_contracts::ReadMark {
            thread_id: thread,
            seq: through,
        };
        let (marked, _) = crate::bot::attention::mark_read(
            &host,
            crate::bot::attention::Reading {
                marks: vec![mark],
                attended: false,
            },
        );
        host.note_read_refreshed(&marked);
        host.publish_refreshed_many(&marked);
        (!marked.is_empty()).then_some(through)
    })
    .await;
    if let Err(err) = marked {
        tracing::warn!(%err, "silent scheduled run: read mark task failed");
    }
}

/// The last news line of an unbroken run of this firing's own news at the start of `lines`.
fn own_news_through(lines: &[LogLine], firing_id: &str, run_id: &RunId) -> Option<u64> {
    let mut through = None;
    for line in lines
        .iter()
        .filter(|line| crate::bot::attention::is_news(line))
    {
        let own = match &line.event {
            LogEvent::InputAccepted(input) => input.client_request_id == firing_id,
            LogEvent::ItemCompleted(done) => &done.run_id == run_id,
            _ => false,
        };
        if !own {
            break;
        }
        through = Some(line.seq);
    }
    through
}
